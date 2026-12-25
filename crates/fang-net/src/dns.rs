//! DNS messages (RFC 1035): builds questions and reads answers. Nothing in an answer is trusted.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

const A: u16 = 1;
const CNAME: u16 = 5;
const AAAA: u16 = 28;
const OPT: u16 = 41;
const INTERNET: u16 = 1;
const MAX_NAME: usize = 255;
/// Aliases that lead to the next name.
const MAX_ALIASES: usize = 16;
const MAX_RECORDS: usize = 256;
/// Questions are filled up to a multiple of this, so that their length says little (RFC 8467).
const BLOCK: usize = 128;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    /// The addresses, and for how many seconds they are valid. The list can be empty.
    Found(Vec<IpAddr>, u32),
    NoSuchName,
}

/// A question for the addresses of `name`. `None` if DNS cannot express the name.
pub(crate) fn question(name: &str, ipv6: bool) -> Option<Vec<u8>> {
    // The number 0 lets servers use their cache (RFC 8484). One question, one extra record,
    // and please look for the answer.
    let mut message = vec![0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 1];
    for label in name.split('.') {
        let length = u8::try_from(label.len()).ok()?;
        if !(1..=63).contains(&length) {
            return None;
        }
        message.push(length);
        message.extend(label.bytes());
    }
    message.push(0);
    if message.len() - 12 > MAX_NAME {
        return None;
    }
    put(&mut message, &[if ipv6 { AAAA } else { A }, INTERNET]);
    // The extra record: 4096 bytes are fine, then options.
    message.push(0);
    put(&mut message, &[OPT, 4096, 0, 0]);
    // Option 8 with no address asks the server not to tell others where the question is from
    // (RFC 7871). Option 12 is padding.
    let used = message.len() + 2 + 8 + 4;
    let padding = used.next_multiple_of(BLOCK) - used;
    put(&mut message, &[8 + 4 + padding as u16, 8, 4, 1, 0]);
    put(&mut message, &[12, padding as u16]);
    message.resize(message.len() + padding, 0);
    Some(message)
}

fn put(message: &mut Vec<u8>, numbers: &[u16]) {
    message.extend(numbers.iter().flat_map(|number| number.to_be_bytes()));
}

/// Reads the answer to [`question`]. The text says what is wrong with it.
pub(crate) fn read(message: &[u8], name: &str, ipv6: bool) -> Result<Answer, &'static str> {
    let short = "the message is too short";
    let mut at = Reader { message, at: 0 };
    let [_, flags, questions, answers, _, _] = [(); 6].map(|()| at.number());
    let (flags, questions, answers) = (
        flags.ok_or(short)?,
        questions.ok_or(short)?,
        answers.ok_or(short)?,
    );
    // An answer to a normal question.
    if flags & 0xf800 != 0x8000 || questions != 1 {
        return Err("it is not an answer");
    }
    let kind = if ipv6 { AAAA } else { A };
    let same = at
        .name()
        .is_some_and(|asked| asked.eq_ignore_ascii_case(name))
        && at.number() == Some(kind)
        && at.number() == Some(INTERNET);
    if !same {
        return Err("it answers another question");
    }
    match flags & 15 {
        0 => {}
        3 => return Ok(Answer::NoSuchName),
        2 => return Err("the server could not find out"),
        5 => return Err("the server refused"),
        _ => return Err("the server reported an error"),
    }
    let mut records = Vec::new();
    for _ in 0..usize::from(answers).min(MAX_RECORDS) {
        let owner = at.name().ok_or(short)?;
        let (record, class) = (at.number().ok_or(short)?, at.number().ok_or(short)?);
        let ttl = u32::from(at.number().ok_or(short)?) << 16 | u32::from(at.number().ok_or(short)?);
        let length = usize::from(at.number().ok_or(short)?);
        let mut data = Reader { message, at: at.at };
        let content = at.take(length).ok_or(short)?;
        if class != INTERNET {
            continue;
        }
        let value = match record {
            A if !ipv6 => {
                let ip: [u8; 4] = content.try_into().map_err(|_| "a broken address")?;
                Value::Address(Ipv4Addr::from(ip).into())
            }
            AAAA if ipv6 => {
                let ip: [u8; 16] = content.try_into().map_err(|_| "a broken address")?;
                Value::Address(Ipv6Addr::from(ip).into())
            }
            CNAME => Value::Alias(data.name().ok_or("a broken alias")?),
            _ => continue,
        };
        records.push((owner, ttl, value));
    }
    Ok(collect(name, &records))
}

enum Value {
    Address(IpAddr),
    Alias(String),
}

/// Follows the aliases. Addresses of names that nobody asked for do not count.
fn collect(name: &str, records: &[(String, u32, Value)]) -> Answer {
    let (mut name, mut valid) = (name, u32::MAX);
    for _ in 0..MAX_ALIASES {
        let (mut found, mut next) = (Vec::new(), None);
        for (owner, ttl, value) in records {
            if !owner.eq_ignore_ascii_case(name) {
                continue;
            }
            valid = valid.min(*ttl);
            match value {
                Value::Address(ip) => found.push(*ip),
                Value::Alias(to) => next = Some(to.as_str()),
            }
        }
        match next {
            Some(to) if found.is_empty() => name = to,
            _ if found.is_empty() => break,
            _ => return Answer::Found(found, valid),
        }
    }
    Answer::Found(Vec::new(), 0)
}

struct Reader<'a> {
    message: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(length)?;
        let bytes = self.message.get(self.at..end)?;
        self.at = end;
        Some(bytes)
    }

    fn number(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }

    /// A name, whose end can be somewhere earlier in the message.
    fn name(&mut self) -> Option<String> {
        let mut name = String::new();
        // While following a pointer, the real position waits here.
        let mut back = None;
        // Pointers only lead to the front, so they cannot go round in circles.
        let mut front = self.at;
        loop {
            let length = self.take(1)?[0];
            match length {
                0 => break,
                1..=63 => {
                    let label = self.take(length.into())?;
                    // Dots and other bytes inside a label could imitate another name.
                    let plain = |byte: &u8| byte.is_ascii_graphic() && *byte != b'.';
                    if !label.iter().all(plain) || name.len() + label.len() >= MAX_NAME {
                        return None;
                    }
                    if !name.is_empty() {
                        name.push('.');
                    }
                    name.extend(label.iter().map(|byte| char::from(*byte)));
                }
                192.. => {
                    let to = usize::from(length & 63) << 8 | usize::from(self.take(1)?[0]);
                    if to >= front {
                        return None;
                    }
                    back.get_or_insert(self.at);
                    front = to;
                    self.at = to;
                }
                _ => return None,
            }
        }
        self.at = back.unwrap_or(self.at);
        Some(name)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An answer with these records after the question: owner, type, seconds and data.
    pub fn answer(asked: &[u8], code: u8, records: &[(&str, u16, u32, &[u8])]) -> Vec<u8> {
        let end = 12 + asked[12..].iter().position(|byte| *byte == 0).unwrap() + 5;
        let mut message = vec![
            0,
            0,
            0x81,
            0x80 | code,
            0,
            1,
            0,
            records.len() as u8,
            0,
            0,
            0,
            0,
        ];
        message.extend(&asked[12..end]);
        for (owner, kind, ttl, data) in records {
            message.extend(name(owner));
            put(&mut message, &[*kind, INTERNET]);
            message.extend(ttl.to_be_bytes());
            put(&mut message, &[data.len() as u16]);
            message.extend(*data);
        }
        message
    }

    /// The name and whether IPv6 was asked for.
    pub fn asked(message: &[u8]) -> (String, bool) {
        let mut at = Reader { message, at: 12 };
        (at.name().unwrap(), at.number() == Some(AAAA))
    }

    fn name(text: &str) -> Vec<u8> {
        let labels = text.split('.');
        let mut bytes: Vec<u8> = labels
            .flat_map(|label| [&[label.len() as u8], label.as_bytes()].concat())
            .collect();
        bytes.push(0);
        bytes
    }

    #[test]
    fn asks_without_saying_much() {
        let short = question("a.test", false).unwrap();
        let long = question("a-much-longer-name.example.test", true).unwrap();
        assert_eq!((short.len(), long.len()), (128, 128));
        assert_eq!(&short[..2], [0, 0]);
        assert_eq!(
            asked(&long),
            ("a-much-longer-name.example.test".into(), true)
        );
        let label = "x".repeat(64);
        for bad in ["", "a..b", ".a", &label, &vec!["x".repeat(60); 5].join(".")] {
            assert!(question(bad, false).is_none(), "{bad}");
        }
    }

    #[test]
    fn reads_addresses_and_aliases() {
        let asked = question("www.a.test", false).unwrap();
        let alias = name("b.test");
        let records: [(&str, u16, u32, &[u8]); 4] = [
            ("evil.test", A, 1, &[6, 6, 6, 6]),
            ("b.test", A, 50, &[1, 2, 3, 4]),
            ("WWW.a.test", CNAME, 30, &alias),
            ("b.test", A, 40, &[1, 2, 3, 5]),
        ];
        let found = read(&answer(&asked, 0, &records), "www.a.test", false);
        let ips = ["1.2.3.4", "1.2.3.5"].map(|ip| ip.parse().unwrap());
        assert_eq!(found, Ok(Answer::Found(ips.into(), 30)));

        let read = |message: &[u8]| read(message, "www.a.test", false);
        assert_eq!(read(&answer(&asked, 3, &[])), Ok(Answer::NoSuchName));
        assert_eq!(read(&answer(&asked, 0, &[])), Ok(Answer::Found(vec![], 0)));
        assert!(read(&answer(&asked, 2, &[])).is_err());
        assert!(read(&asked).is_err(), "a question is no answer");
        let other = question("other.test", false).unwrap();
        assert!(read(&answer(&other, 0, &[])).is_err());
        // An alias that leads to itself.
        let round = answer(&asked, 0, &[("www.a.test", CNAME, 9, &name("www.a.test"))]);
        assert_eq!(read(&round), Ok(Answer::Found(vec![], 0)));
    }

    #[test]
    fn follows_pointers_only_to_the_front() {
        let mut message = question("a.test", false).unwrap();
        message = answer(&message, 0, &[]);
        message[7] = 1;
        let record = message.len();
        message.extend([192, 12, 0, 1, 0, 1, 0, 0, 0, 9, 0, 4, 1, 2, 3, 4]);
        let ip = "1.2.3.4".parse().unwrap();
        let right = Ok(Answer::Found(vec![ip], 9));
        assert_eq!(read(&message, "a.test", false), right);
        message[record + 1] = record as u8;
        assert!(read(&message, "a.test", false).is_err());
    }

    #[test]
    fn survives_broken_messages() {
        let asked = question("www.a.test", false).unwrap();
        let alias = name("b.test");
        let records: [(&str, u16, u32, &[u8]); 2] = [
            ("www.a.test", CNAME, 30, &alias),
            ("b.test", A, 50, &[1, 2, 3, 4]),
        ];
        let good = answer(&asked, 0, &records);
        for length in 0..good.len() {
            let _ = read(&good[..length], "www.a.test", false);
        }
        let mut seed = 7u64;
        for _ in 0..200_000 {
            let mut bad = good.clone();
            for _ in 0..3 {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                let at = (seed >> 33) as usize % bad.len();
                bad[at] = (seed >> 50) as u8;
            }
            let _ = read(&bad, "www.a.test", seed & 1 == 0);
        }
    }
}
