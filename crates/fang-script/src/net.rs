//! What scripts ask the web for, and bytes on their way between scripts and the page.

use crate::world::{page, text_arg, world};
use fang_js::{Args, Key, NativeFn, ObjId, Res, Value, Vm};
use fang_sandbox::web::{Ask, Credentials, Freshness, Head, Mode, News, Part, Redirects};
use std::collections::{HashMap, VecDeque};

/// Requests without an end that one page may have. Browsers with more get slow anyway.
const MAX_RUNNING: usize = 256;
/// Everything that is inside of `blob:` addresses, in bytes.
const MAX_BLOBS: usize = 128 << 20;
/// Pieces are put together up to this size, so that a large file does not cause many tasks.
const PIECE: usize = 1 << 20;

/// What is behind `blob:` addresses: the bytes with their type.
pub type Blobs = HashMap<String, (Vec<u8>, String)>;

/// The requests of a page.
#[derive(Default)]
pub(crate) struct Net {
    /// The function that hears all news.
    pub hook: Option<Value>,
    last: u32,
    running: Vec<u32>,
    news: VecDeque<(u32, News)>,
    /// A timer comes next, so that neither has to wait for the end of the other.
    pub pause: bool,
}

impl Net {
    pub fn push(&mut self, id: u32, news: News) {
        if !self.running.contains(&id) {
            return;
        }
        if matches!(news, News::End(_)) {
            self.running.retain(|own| *own != id);
        }
        if let (Some((last, News::Piece(old))), News::Piece(new)) = (self.news.back_mut(), &news)
            && *last == id
            && old.len() + new.len() <= PIECE
        {
            return old.extend(new);
        }
        self.news.push_back((id, news));
    }

    pub fn next(&mut self) -> Option<(u32, News)> {
        self.news.pop_front()
    }

    pub fn running(&self) -> usize {
        self.running.len()
    }

    fn number(&mut self) -> u32 {
        self.last += 1;
        self.last
    }

    fn start(&mut self) -> u32 {
        let id = self.number();
        self.running.push(id);
        if self.running.len() > MAX_RUNNING {
            self.push(id, News::End(Err("too many requests".into())));
        }
        id
    }

    fn is_running(&self, id: u32) -> bool {
        self.running.contains(&id)
    }
}

/// Tells scripts what happened to a request.
pub(crate) fn tell(vm: &mut Vm, id: u32, news: News) -> Res<()> {
    let Some(hook) = world(vm).net.hook else {
        return Ok(());
    };
    let mut args = vec![Value::num(id.into())];
    match news {
        News::Head(head) => {
            args.push(Value::int(0));
            args.extend(head_values(vm, &head));
        }
        News::Piece(bytes) => {
            args.push(Value::int(1));
            args.push(Value::obj(vm.new_buffer(bytes)?));
        }
        News::End(result) => {
            args.push(Value::int(2));
            args.extend(result.err().map(|error| vm.string(&error)));
        }
    }
    crate::timers::call(vm, hook, Value::UNDEFINED, &args)
}

fn head_values(vm: &mut Vm, head: &Head) -> [Value; 4] {
    let url = vm.string(&head.url);
    let headers = head.headers.iter().flat_map(|(name, value)| [name, value]);
    let headers: Vec<_> = headers.map(|text| vm.string(text)).collect();
    let headers = Value::obj(vm.array(headers));
    [
        Value::int(head.status.into()),
        url,
        Value::int(head.shape as i32),
        headers,
    ]
}

/// Calls `f` for everything in an array.
fn each(vm: &mut Vm, list: Value, mut f: impl FnMut(&mut Vm, Value) -> Res<()>) -> Res<()> {
    let Some(list) = list.as_obj() else {
        return Ok(());
    };
    let length = vm.get_name(list, "length")?;
    for n in 0..vm.to_uint32(length)? {
        let v = vm.get(list, Key::Index(n))?;
        f(vm, v)?;
    }
    Ok(())
}

fn number(vm: &mut Vm, of: ObjId, name: &str) -> Res<u64> {
    let v = vm.get_name(of, name)?;
    Ok(vm.to_number(v)? as u64)
}

/// The bytes of a buffer, a view or a text.
fn bytes(vm: &mut Vm, v: Value) -> Res<Option<Vec<u8>>> {
    if v.is_str() {
        return Ok(Some(vm.to_text(v)?.into_bytes()));
    }
    Ok(vm.bytes(v).map(<[u8]>::to_vec))
}

/// The request that the arguments describe.
fn ask(vm: &mut Vm, a: &Args) -> Res<Ask> {
    let mut headers = Vec::new();
    let mut name = None;
    let list = vm.arg(a, 2);
    each(vm, list, |vm, v| {
        let text = vm.to_text(v)?;
        match name.take() {
            Some(name) => headers.push((name, text)),
            None => name = Some(text),
        }
        Ok(())
    })?;
    let mut body = Vec::new();
    let list = vm.arg(a, 3);
    each(vm, list, |vm, v| {
        if let Some(new) = bytes(vm, v)? {
            // Many small pieces would cost more than they hold.
            match body.last_mut() {
                Some(Part::Bytes(old)) => old.extend(new),
                _ => body.push(Part::Bytes(new)),
            }
        } else if let Some(part) = v.as_obj() {
            body.push(Part::File {
                number: number(vm, part, "number")? as u32,
                start: number(vm, part, "start")?,
                length: number(vm, part, "size")?,
            });
        }
        Ok(())
    })?;
    Ok(Ask {
        method: text_arg(vm, a, 0)?,
        url: text_arg(vm, a, 1)?,
        headers,
        body,
        mode: match &*text_arg(vm, a, 4)? {
            "same-origin" => Mode::SameOrigin,
            "no-cors" => Mode::NoCors,
            _ => Mode::Cors,
        },
        credentials: match &*text_arg(vm, a, 5)? {
            "omit" => Credentials::Omit,
            "include" => Credentials::Include,
            _ => Credentials::SameOrigin,
        },
        redirects: match &*text_arg(vm, a, 6)? {
            "error" => Redirects::Refuse,
            "manual" => Redirects::Manual,
            _ => Redirects::Follow,
        },
        freshness: match &*text_arg(vm, a, 7)? {
            "reload" => Freshness::Reload,
            "nothing" => Freshness::Nothing,
            _ => Freshness::Default,
        },
    })
}

/// Functions for our own scripts.
pub(crate) const NATIVES: &[(&str, NativeFn)] = &[
    ("hear", |vm, a| {
        let f = vm.arg(a, 0);
        world(vm).net.hook = Some(f).filter(|f| vm.is_callable(*f));
        Ok(Value::UNDEFINED)
    }),
    ("send", |vm, a| {
        let ask = ask(vm, a)?;
        let net = &mut world(vm).net;
        let id = net.start();
        if net.is_running(id) {
            page(vm).fetch(id, ask);
        }
        Ok(Value::num(id.into()))
    }),
    ("sendNow", |vm, a| {
        let ask = ask(vm, a)?;
        let id = world(vm).net.number();
        let Some((head, body)) = page(vm).fetch_now(id, ask) else {
            return Ok(Value::NULL);
        };
        let mut all = head_values(vm, &head).to_vec();
        all.push(Value::obj(vm.new_buffer(body)?));
        Ok(Value::obj(vm.array(all)))
    }),
    ("readFile", |vm, a| {
        let number = |vm: &mut Vm, n| {
            let v = vm.arg(a, n);
            vm.to_number(v).map(|number| number as u64)
        };
        let (file, start, length) = (number(vm, 0)?, number(vm, 1)?, number(vm, 2)?);
        let net = &mut world(vm).net;
        let id = net.start();
        if net.is_running(id) {
            page(vm).read_file(id, file as u32, start, length);
        }
        Ok(Value::num(id.into()))
    }),
    ("abort", |vm, a| {
        let v = vm.arg(a, 0);
        let id = vm.to_uint32(v)?;
        let net = &mut world(vm).net;
        net.news.retain(|(own, _)| *own != id);
        if net.is_running(id) {
            net.running.retain(|own| *own != id);
            page(vm).abort(id);
        }
        Ok(Value::UNDEFINED)
    }),
    ("log", |vm, a| {
        let text = text_arg(vm, a, 0)?;
        page(vm).log(&text);
        Ok(Value::UNDEFINED)
    }),
    // What a `data:` or `blob:` address holds.
    ("inside", |vm, a| {
        let url = text_arg(vm, a, 0)?;
        let Some((bytes, kind)) = page(vm).inside(&url) else {
            return Ok(Value::NULL);
        };
        let bytes = Value::obj(vm.new_buffer(bytes)?);
        let kind = vm.string(&kind);
        Ok(Value::obj(vm.array(vec![bytes, kind])))
    }),
    ("share", |vm, a| {
        let (url, kind) = (text_arg(vm, a, 0)?, text_arg(vm, a, 2)?);
        let list = vm.arg(a, 1);
        if list.is_nullish() {
            page(vm).blobs().remove(&url);
            return Ok(Value::UNDEFINED);
        }
        let all = join(vm, list)?;
        let blobs = page(vm).blobs();
        let used: usize = blobs.values().map(|(bytes, _)| bytes.len()).sum();
        if used + all.len() > MAX_BLOBS {
            return vm.range_error("too much in addresses");
        }
        blobs.insert(url, (all, kind));
        Ok(Value::UNDEFINED)
    }),
    ("join", |vm, a| {
        let list = vm.arg(a, 0);
        let all = join(vm, list)?;
        Ok(Value::obj(vm.new_buffer(all)?))
    }),
    ("encode", |vm, a| {
        let text = text_arg(vm, a, 0)?;
        Ok(Value::obj(vm.new_buffer(text.into_bytes())?))
    }),
    // Bytes as text. The type can say which encoding they have.
    ("text", |vm, a| {
        let (list, kind) = (vm.arg(a, 0), text_arg(vm, a, 1)?);
        let all = join(vm, list)?;
        vm.tick(all.len() / 64)?;
        let (text, valid) = match &*kind {
            "bytes" => (all.iter().copied().map(char::from).collect(), true),
            _ => page(vm).decode(&all, &kind),
        };
        let strict = vm.arg(a, 2);
        if !valid && vm.to_bool(strict) {
            return Ok(Value::NULL);
        }
        Ok(vm.string(&text))
    }),
    ("encoding", |vm, a| {
        let label = text_arg(vm, a, 0)?;
        let name = page(vm).encoding(&label);
        Ok(name.map_or(Value::NULL, |name| vm.string(&name)))
    }),
];

fn join(vm: &mut Vm, list: Value) -> Res<Vec<u8>> {
    let mut all = Vec::new();
    each(vm, list, |vm, v| {
        if v.is_str() {
            all.extend(vm.to_text(v)?.into_bytes());
        } else if let Some(more) = vm.bytes(v) {
            all.extend(more);
        }
        vm.reserve(all.len())
    })?;
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_pieces_together() {
        let mut net = Net::default();
        let id = net.start();
        net.push(9, News::End(Ok(())));
        for _ in 0..3 {
            net.push(id, News::Piece(vec![1; PIECE / 2]));
        }
        net.push(id, News::End(Ok(())));
        net.push(id, News::Piece(vec![1]));
        assert_eq!(net.next(), Some((id, News::Piece(vec![1; PIECE]))));
        assert_eq!(net.next(), Some((id, News::Piece(vec![1; PIECE / 2]))));
        assert_eq!(net.next(), Some((id, News::End(Ok(())))));
        assert!(net.next().is_none() && net.running() == 0);
    }

    #[test]
    fn refuses_floods() {
        let mut net = Net::default();
        for _ in 0..MAX_RUNNING {
            let id = net.start();
            assert!(net.is_running(id));
        }
        let id = net.start();
        assert!(!net.is_running(id));
        assert!(matches!(net.next(), Some((own, News::End(Err(_)))) if own == id));
    }
}
