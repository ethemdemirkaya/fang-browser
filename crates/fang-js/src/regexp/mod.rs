//! Regular expressions: a parser, a compiler to small instructions and a matcher that goes
//! back when it took a wrong way.
//!
//! The matcher keeps its state in one object and stops after a number of steps, so that the
//! engine can look at its limits. A pattern can therefore be slow, but it cannot hang.

mod fold;
mod matcher;
mod parse;
mod set;

pub(crate) use matcher::{Matcher, Status};
use set::Set;

use crate::limits::Stack;
use crate::string::Text;

pub(crate) mod flag {
    pub const GLOBAL: u8 = 1;
    pub const IGNORE_CASE: u8 = 2;
    pub const MULTILINE: u8 = 4;
    pub const DOT_ALL: u8 = 8;
    pub const UNICODE: u8 = 16;
    pub const STICKY: u8 = 32;
    pub const INDICES: u8 = 64;
    pub const SETS: u8 = 128;
}

/// The flags of a text like `gi`, or nothing if one is unknown or there twice.
pub(crate) fn parse_flags(t: Text) -> Option<u8> {
    let mut out = 0;
    for u in t.units() {
        let bit = match u.min(255) as u8 {
            b'g' => flag::GLOBAL,
            b'i' => flag::IGNORE_CASE,
            b'm' => flag::MULTILINE,
            b's' => flag::DOT_ALL,
            b'u' => flag::UNICODE,
            b'y' => flag::STICKY,
            b'd' => flag::INDICES,
            b'v' => flag::SETS,
            _ => return None,
        };
        if out & bit != 0 {
            return None;
        }
        out |= bit;
    }
    (out & (flag::UNICODE | flag::SETS) != flag::UNICODE | flag::SETS).then_some(out)
}

/// What a pattern means before it is compiled.
enum Node {
    Empty,
    /// A character, and whether big and small letters are the same.
    Char(u32, bool),
    /// Any character, or any but line ends.
    Any(bool),
    Set(Set, bool),
    Cat(Vec<Node>),
    Alt(Vec<Node>),
    Group(u32, Box<Node>),
    Look {
        behind: bool,
        negative: bool,
        node: Box<Node>,
    },
    Repeat {
        node: Box<Node>,
        min: u32,
        max: u32,
        greedy: bool,
        groups: (u32, u32),
    },
    /// One of these groups, the one that matched.
    Back(Vec<u32>, bool),
    /// The same by name, until all names are known.
    BackName(Vec<u16>, bool),
    Start(bool),
    End(bool),
    Word {
        not: bool,
        ignore: bool,
    },
}

#[derive(Clone, Copy, Debug)]
enum Inst {
    Char(u32),
    /// A character in its folded form.
    CharFold(u32),
    Any,
    /// Anything but a line end.
    Dot,
    Set(u32),
    SetFold(u32),
    /// The same instructions going back in the text, for looking behind.
    BackChar(u32),
    BackCharFold(u32),
    BackAny,
    BackDot,
    BackSet(u32),
    BackSetFold(u32),
    /// Try the first way and then the second.
    Split(u32, u32),
    Jump(u32),
    /// Repeats the next instruction, which takes one character.
    Run {
        min: u32,
        max: u32,
        greedy: bool,
    },
    /// Writes the place into a register.
    Save(u32),
    Clear(u32, u32),
    Zero(u32),
    /// Counted loops: the register of the count and where to go after the loop.
    Loop {
        count: u32,
        min: u32,
        max: u32,
        greedy: bool,
        exit: u32,
    },
    LoopEnd {
        count: u32,
        start: u32,
    },
    /// Fails if nothing was taken since the place in the register, unless the loop still
    /// has to reach its minimum.
    Progress(u32),
    ProgressMin {
        place: u32,
        count: u32,
        min: u32,
    },
    /// Looks ahead or behind until `LookEnd`, then goes on at the given place.
    Look {
        negative: bool,
        next: u32,
    },
    LookEnd,
    Start(bool),
    End(bool),
    Word {
        not: bool,
        ignore: bool,
    },
    /// Index into `refs`.
    Ref {
        list: u32,
        ignore: bool,
        back: bool,
    },
    Match,
}

pub(crate) struct Program {
    code: Box<[Inst]>,
    sets: Box<[Set]>,
    refs: Box<[Box<[u32]>]>,
    /// Groups, counting the whole match.
    pub groups: u32,
    regs: u32,
    pub flags: u8,
    /// Names and their groups, in the order of the pattern.
    pub names: Vec<(Vec<u16>, Vec<u32>)>,
    /// Every match starts with one of these.
    first: Option<Set>,
}

impl Program {
    pub fn unicode(&self) -> bool {
        self.flags & (flag::UNICODE | flag::SETS) != 0
    }

    pub fn has(&self, f: u8) -> bool {
        self.flags & f != 0
    }
}

pub(crate) fn compile(source: Text, flags: Text, stack: Stack) -> Result<Program, String> {
    let Some(flags) = parse_flags(flags) else {
        return Err("invalid flags of a regular expression".into());
    };
    let parsed = parse::parse(source, flags, stack)
        .map_err(|e| format!("invalid regular expression: {e}"))?;
    let mut c = Compiler {
        code: Vec::new(),
        sets: Vec::new(),
        refs: Vec::new(),
        regs: parsed.groups * 2,
        unicode: flags & (flag::UNICODE | flag::SETS) != 0,
    };
    c.code.push(Inst::Save(0));
    c.node(&parsed.node, false);
    c.code.push(Inst::Save(1));
    c.code.push(Inst::Match);
    let first = first_of(&parsed.node, c.unicode);
    Ok(Program {
        code: c.code.into(),
        sets: c.sets.into(),
        refs: c.refs.into(),
        groups: parsed.groups,
        regs: c.regs,
        flags,
        names: parsed.names,
        first,
    })
}

/// What a match can start with, if that is easy to say.
fn first_of(n: &Node, unicode: bool) -> Option<Set> {
    match n {
        Node::Char(c, false) if *c < 0x10000 || !unicode => Some(Set::from_ranges(vec![(*c, *c)])),
        Node::Char(c, true) if *c < 128 => {
            let mut all: Vec<(u32, u32)> = fold::equivalents(*c, unicode).map(|c| (c, c)).collect();
            all.push((*c, *c));
            Some(Set::from_ranges(all))
        }
        // Halves of pairs would need more care.
        Node::Set(s, false) if s.max() < 0xD800 => Some(s.clone()),
        Node::Group(_, n) => first_of(n, unicode),
        Node::Repeat { node, min, .. } if *min > 0 => first_of(node, unicode),
        Node::Cat(all) => first_of(all.iter().find(|n| !matches!(n, Node::Empty))?, unicode),
        Node::Alt(all) => {
            let mut out = Vec::new();
            for n in all {
                out.extend(first_of(n, unicode)?.ranges());
            }
            Some(Set::from_ranges(out))
        }
        _ => None,
    }
}

struct Compiler {
    code: Vec<Inst>,
    sets: Vec<Set>,
    refs: Vec<Box<[u32]>>,
    regs: u32,
    unicode: bool,
}

/// Can it match without taking anything?
fn can_be_empty(n: &Node) -> bool {
    match n {
        Node::Char(..) | Node::Any(_) | Node::Set(..) => false,
        Node::Cat(all) => all.iter().all(can_be_empty),
        Node::Alt(all) => all.iter().any(can_be_empty),
        Node::Group(_, n) => can_be_empty(n),
        Node::Repeat { node, min, .. } => *min == 0 || can_be_empty(node),
        _ => true,
    }
}

impl Compiler {
    fn at(&self) -> u32 {
        self.code.len() as u32
    }

    fn reg(&mut self) -> u32 {
        self.regs += 1;
        self.regs - 1
    }

    fn node(&mut self, n: &Node, back: bool) {
        match n {
            Node::Empty | Node::BackName(..) => {}
            Node::Char(c, ignore) => {
                let c = if *ignore {
                    fold::canonical(*c, self.unicode)
                } else {
                    *c
                };
                // Letters that have no other form need no folding.
                let fold = *ignore && fold::equivalents(c, self.unicode).any(|e| e != c);
                self.code.push(match (fold, back) {
                    (false, false) => Inst::Char(c),
                    (false, true) => Inst::BackChar(c),
                    (true, false) => Inst::CharFold(c),
                    (true, true) => Inst::BackCharFold(c),
                });
            }
            Node::Any(all) => self.code.push(match (all, back) {
                (true, false) => Inst::Any,
                (true, true) => Inst::BackAny,
                (false, false) => Inst::Dot,
                (false, true) => Inst::BackDot,
            }),
            Node::Set(s, ignore) => {
                let i = match self.sets.iter().position(|x| x == s) {
                    Some(i) => i,
                    None => {
                        self.sets.push(s.clone());
                        self.sets.len() - 1
                    }
                } as u32;
                self.code.push(match (ignore, back) {
                    (false, false) => Inst::Set(i),
                    (false, true) => Inst::BackSet(i),
                    (true, false) => Inst::SetFold(i),
                    (true, true) => Inst::BackSetFold(i),
                });
            }
            Node::Cat(all) => {
                if back {
                    all.iter().rev().for_each(|n| self.node(n, back));
                } else {
                    all.iter().for_each(|n| self.node(n, back));
                }
            }
            Node::Alt(all) => {
                let mut ends = Vec::new();
                for (i, n) in all.iter().enumerate() {
                    if i + 1 == all.len() {
                        self.node(n, back);
                        break;
                    }
                    let split = self.code.len();
                    self.code.push(Inst::Match);
                    self.node(n, back);
                    ends.push(self.code.len());
                    self.code.push(Inst::Match);
                    self.code[split] = Inst::Split(split as u32 + 1, self.at());
                }
                let end = self.at();
                ends.into_iter()
                    .for_each(|e| self.code[e] = Inst::Jump(end));
            }
            Node::Group(i, n) => {
                let (a, b) = if back {
                    (i * 2 + 1, i * 2)
                } else {
                    (i * 2, i * 2 + 1)
                };
                self.code.push(Inst::Save(a));
                self.node(n, back);
                self.code.push(Inst::Save(b));
            }
            Node::Look {
                behind,
                negative,
                node,
            } => {
                let at = self.code.len();
                self.code.push(Inst::Match);
                self.node(node, *behind);
                self.code.push(Inst::LookEnd);
                self.code[at] = Inst::Look {
                    negative: *negative,
                    next: self.at(),
                };
            }
            Node::Repeat {
                node,
                min,
                max,
                greedy,
                groups,
            } => self.repeat(node, *min, *max, *greedy, *groups, back),
            Node::Back(all, ignore) => {
                self.refs.push(all.clone().into());
                self.code.push(Inst::Ref {
                    list: self.refs.len() as u32 - 1,
                    ignore: *ignore,
                    back,
                });
            }
            Node::Start(m) => self.code.push(Inst::Start(*m)),
            Node::End(m) => self.code.push(Inst::End(*m)),
            Node::Word { not, ignore } => self.code.push(Inst::Word {
                not: *not,
                ignore: *ignore,
            }),
        }
    }

    fn repeat(
        &mut self,
        node: &Node,
        min: u32,
        max: u32,
        greedy: bool,
        groups: (u32, u32),
        back: bool,
    ) {
        if max == 0 {
            return;
        }
        if (min, max) == (1, 1) {
            return self.node(node, back);
        }
        if !back && matches!(node, Node::Char(..) | Node::Any(_) | Node::Set(..)) {
            self.code.push(Inst::Run { min, max, greedy });
            return self.node(node, back);
        }
        let check = can_be_empty(node);
        let place = if check { self.reg() } else { 0 };
        let clear = |c: &mut Compiler| {
            if groups.0 < groups.1 {
                c.code.push(Inst::Clear(groups.0, groups.1));
            }
        };
        if min == 0 && (max == 1 || max == u32::MAX) {
            let split = self.at();
            self.code.push(Inst::Match);
            if check {
                self.code.push(Inst::Save(place));
            }
            clear(self);
            self.node(node, back);
            if check {
                self.code.push(Inst::Progress(place));
            }
            if max != 1 {
                self.code.push(Inst::Jump(split));
            }
            let end = self.at();
            self.code[split as usize] = if greedy {
                Inst::Split(split + 1, end)
            } else {
                Inst::Split(end, split + 1)
            };
            return;
        }
        let count = self.reg();
        self.code.push(Inst::Zero(count));
        let start = self.at();
        self.code.push(Inst::Match);
        if check {
            self.code.push(Inst::Save(place));
        }
        clear(self);
        self.node(node, back);
        if check {
            self.code.push(Inst::ProgressMin { place, count, min });
        }
        self.code.push(Inst::LoopEnd { count, start });
        self.code[start as usize] = Inst::Loop {
            count,
            min,
            max,
            greedy,
            exit: self.at(),
        };
    }
}
