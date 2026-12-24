//! Turns filter lists into the form of the engine, in a process of its own.
//!
//! Reading the lists takes much more RAM than the finished rules, and a program cannot give
//! all of it back. The process ends after its work, so everything is free again. It has no
//! rights, like a page process, because the lists come from other people.

use fang_sandbox::{lock_down, pipes};
use std::io::{self, Read, Write};
use std::sync::mpsc::channel;
use std::time::Duration;

/// The process says this after it gave up its rights.
const HELLO: &[u8; 8] = b"filters1";
/// Comes instead of the length of the next list.
const END: u32 = u32::MAX;
const MAX_LIST: u32 = 16 << 20;
/// All lists together.
pub const MAX_LISTS: usize = 48 << 20;
const MAX_RULES: u32 = 64 << 20;
/// Even a slow computer needs only some seconds.
const MAX_TIME: Duration = Duration::from_secs(120);

type Pipes = (Box<dyn Write + Send>, Box<dyn Read + Send>);

#[cfg(not(test))]
fn start() -> io::Result<(Option<fang_sandbox::Process>, Pipes)> {
    use fang_sandbox::Mode;
    let (argument, mode) = if crate::page::is_sandboxed() {
        ("--filter-process", Mode::Locked)
    } else {
        ("--filter-process-with-all-rights", Mode::Open)
    };
    let started = fang_sandbox::start(&std::env::current_exe()?, argument, mode)?;
    let pipes = (Box::new(started.to) as _, Box::new(started.from) as _);
    Ok((Some(started.process), pipes))
}

/// The program of the tests cannot be started like this, so they use a thread.
#[cfg(test)]
fn start() -> io::Result<(Option<fang_sandbox::Process>, Pipes)> {
    let ((reads, to), (from, writes)) = (io::pipe()?, io::pipe()?);
    std::thread::spawn(move || run(reads, writes));
    Ok((None, (Box::new(to), Box::new(from))))
}

/// The entry of the process. Returns `None` for other arguments.
pub fn filter_process(arguments: &[&str]) -> Option<io::Result<()>> {
    let (read, write, locked) = match arguments {
        ["--filter-process", read, write] => (read, write, true),
        ["--filter-process-with-all-rights", read, write] => (read, write, false),
        _ => return None,
    };
    let Some((from, to)) = pipes(read, write) else {
        return Some(Err(io::ErrorKind::InvalidInput.into()));
    };
    if locked && let Err(error) = lock_down() {
        return Some(Err(error));
    }
    Some(run(from, to))
}

fn run(mut from: impl Read, mut to: impl Write) -> io::Result<()> {
    to.write_all(HELLO)?;
    let mut lists = Vec::new();
    while let Some(list) = receive(&mut from, MAX_LIST)? {
        lists.push(String::from_utf8(list).map_err(io::Error::other)?);
    }
    let rules = fang_shields::compile(lists).map_err(io::Error::other)?;
    send(&mut to, &rules)
}

fn send(to: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    let length = u32::try_from(bytes.len()).map_err(io::Error::other)?;
    to.write_all(&length.to_le_bytes())?;
    to.write_all(bytes)?;
    to.flush()
}

/// `None` at the end.
fn receive(from: &mut impl Read, max: u32) -> io::Result<Option<Vec<u8>>> {
    let mut length = [0; 4];
    from.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length);
    if length == END {
        return Ok(None);
    }
    if length > max {
        return Err(io::Error::other("too much data"));
    }
    // Grows with what really arrives.
    let mut bytes = Vec::new();
    from.take(length.into()).read_to_end(&mut bytes)?;
    if bytes.len() != length as usize {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Some(bytes))
}

/// Gives the rules for all these lists, for [`fang_shields::Shields::restore`]. The lists are
/// read one after the other, so that only one is in memory here.
pub fn compile(lists: impl Iterator<Item = String>) -> io::Result<Vec<u8>> {
    let (process, (mut to, mut from)) = start()?;
    let (done, wait) = channel::<()>();
    let work = move || {
        let mut hello = [0; HELLO.len()];
        from.read_exact(&mut hello)?;
        if hello != *HELLO {
            return Err(io::Error::other("the filter process did not start"));
        }
        for list in lists {
            send(&mut to, list.as_bytes())?;
        }
        to.write_all(&END.to_le_bytes())?;
        to.flush()?;
        receive(&mut from, MAX_RULES)?.ok_or(io::ErrorKind::InvalidData.into())
    };
    std::thread::scope(|scope| {
        let process = process.as_ref();
        scope.spawn(move || {
            // Reading from its pipes ends when it does.
            let _ = wait.recv_timeout(MAX_TIME);
            if let Some(process) = process {
                process.stop();
            }
        });
        let result = work();
        drop(done);
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_lists() {
        let lists = ["! a\n||ads.test^\n", "! b\na.test##.ad\n"];
        let rules = compile(lists.into_iter().map(str::to_owned)).unwrap();
        let shields = fang_shields::Shields::default();
        shields.restore(rules).unwrap();
        let page = fang_net::Url::parse("https://a.test/").unwrap();
        assert_eq!(shields.cosmetics(&page).hide, [".ad"]);
        assert!(compile(["<html>".to_owned()].into_iter()).is_err());
    }

    #[test]
    fn does_not_believe_lengths() {
        let read = |bytes: &[u8]| receive(&mut &*bytes, 10);
        assert!(read(&[11, 0, 0, 0, 1]).is_err());
        assert!(read(&[5, 0, 0, 0, 1]).is_err());
        assert!(read(&[1]).is_err());
        assert_eq!(read(&[1, 0, 0, 0, 7]).unwrap(), Some(vec![7]));
        assert_eq!(read(&END.to_le_bytes()).unwrap(), None);
    }
}
