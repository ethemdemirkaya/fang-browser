//! Runs a compiled pattern on a text.

use super::*;
use crate::string::is_line_end;

/// Something to do when the matcher goes back.
#[derive(Clone, Copy)]
enum Frame {
    /// Try this place in the code with this place in the text.
    Branch(u32, u32),
    /// Give a register its old value.
    Restore(u32, u32),
    /// A greedy run of single characters that can give back some: code after it, the least
    /// place and the current one.
    Greedy { pc: u32, low: u32, at: u32 },
    /// A lazy run that can take more: the instruction, the place and how many it may take.
    Lazy { pc: u32, at: u32, left: u32 },
    /// The start of looking ahead or behind: where the text was and the instruction.
    Look(u32, u32),
}

/// A place that is not there.
pub(crate) const NONE: u32 = u32::MAX;

pub(crate) enum Status {
    /// The registers hold the match.
    Found,
    NotFound,
    /// The steps are used up. It can go on.
    More,
    /// Going back needs too much memory.
    TooBig,
}

pub(crate) struct Matcher {
    pc: u32,
    at: u32,
    start: u32,
    pub regs: Vec<u32>,
    stack: Vec<Frame>,
    looks: Vec<u32>,
    running: bool,
}

const MAX_STACK: usize = 4 << 20;

impl Matcher {
    pub fn new(p: &Program, start: usize) -> Matcher {
        Matcher {
            pc: 0,
            at: 0,
            start: start as u32,
            regs: vec![NONE; p.regs as usize],
            stack: Vec::new(),
            looks: Vec::new(),
            running: false,
        }
    }

    /// Looks for a match from the start on, or only there.
    pub fn run(&mut self, p: &Program, t: Text, only_here: bool, mut steps: usize) -> Status {
        loop {
            if !self.running {
                if !only_here && let Some(first) = &p.first {
                    // Skip places where no match can start.
                    let mut i = self.start as usize;
                    while i < t.len() && !first.has(t.at(i) as u32) {
                        i += 1;
                    }
                    if p.unicode() {
                        // Not in the middle of a pair, whose parts are no characters.
                        i = t.pair_start(i).max(self.start as usize);
                    }
                    steps = steps.saturating_sub((i - self.start as usize) / 8);
                    self.start = i as u32;
                }
                if self.start as usize > t.len() {
                    return Status::NotFound;
                }
                self.pc = 0;
                self.at = self.start;
                self.regs.fill(NONE);
                self.running = true;
            }
            let s = match t {
                Text::Latin(b) => self.go(p, Latin(b), &mut steps),
                Text::Wide(w) => self.go(p, Wide(w), &mut steps),
            };
            match s {
                Status::NotFound if !only_here => {
                    self.running = false;
                    let (_, n) = if p.unicode() && (self.start as usize) < t.len() {
                        t.code_point(self.start as usize)
                    } else {
                        (0, 1)
                    };
                    self.start += n as u32;
                    if self.start as usize > t.len() {
                        return Status::NotFound;
                    }
                }
                s => return s,
            }
        }
    }

    fn set(&mut self, reg: u32, v: u32) {
        let old = std::mem::replace(&mut self.regs[reg as usize], v);
        if old != v {
            self.stack.push(Frame::Restore(reg, old));
        }
    }

    fn go<S: Source>(&mut self, p: &Program, t: S, steps: &mut usize) -> Status {
        let unicode = p.unicode();
        let len = t.len() as u32;
        loop {
            if *steps == 0 {
                return Status::More;
            }
            *steps -= 1;
            if self.stack.len() > MAX_STACK {
                return Status::TooBig;
            }
            let ok = match p.code[self.pc as usize] {
                Inst::Split(a, b) => {
                    self.stack.push(Frame::Branch(b, self.at));
                    self.pc = a;
                    continue;
                }
                Inst::Jump(to) => {
                    self.pc = to;
                    continue;
                }
                Inst::Save(r) => {
                    self.set(r, self.at);
                    true
                }
                Inst::Zero(r) => {
                    self.set(r, 0);
                    true
                }
                Inst::Clear(a, b) => {
                    for r in a * 2..b * 2 {
                        self.set(r, NONE);
                    }
                    true
                }
                Inst::Loop {
                    count,
                    min,
                    max,
                    greedy,
                    exit,
                } => {
                    let n = self.regs[count as usize];
                    if n >= max {
                        self.pc = exit;
                        continue;
                    }
                    if n >= min {
                        if !greedy {
                            self.stack.push(Frame::Branch(self.pc + 1, self.at));
                            self.pc = exit;
                            continue;
                        }
                        self.stack.push(Frame::Branch(exit, self.at));
                    }
                    true
                }
                Inst::LoopEnd { count, start } => {
                    let n = self.regs[count as usize];
                    self.set(count, n.saturating_add(1));
                    self.pc = start;
                    continue;
                }
                Inst::Progress(r) => self.regs[r as usize] != self.at,
                Inst::ProgressMin { place, count, min } => {
                    self.regs[place as usize] != self.at || self.regs[count as usize] < min
                }
                Inst::Run { min, max, greedy } => {
                    let one = p.code[self.pc as usize + 1];
                    let mut n = 0;
                    let want = if greedy { max } else { min };
                    let mut low = if min == 0 { self.at } else { NONE };
                    while n < want
                        && let Some(next) = take(p, t, one, self.at, unicode)
                    {
                        self.at = next;
                        n += 1;
                        if n == min {
                            low = next;
                        }
                    }
                    *steps = steps.saturating_sub(n as usize / 4);
                    if n < min {
                        false
                    } else {
                        let pc = self.pc + 2;
                        if greedy && self.at > low {
                            self.stack.push(Frame::Greedy {
                                pc,
                                low,
                                at: self.at,
                            });
                        } else if !greedy && max > min {
                            self.stack.push(Frame::Lazy {
                                pc: self.pc,
                                at: self.at,
                                left: max - min,
                            });
                        }
                        self.pc = pc;
                        continue;
                    }
                }
                Inst::Look { .. } => {
                    self.looks.push(self.stack.len() as u32);
                    self.stack.push(Frame::Look(self.pc, self.at));
                    true
                }
                Inst::LookEnd => {
                    let from = self.looks.pop().unwrap_or(0) as usize;
                    let Frame::Look(pc, at) = self.stack[from] else {
                        return Status::NotFound;
                    };
                    let Inst::Look { negative, next } = p.code[pc as usize] else {
                        return Status::NotFound;
                    };
                    if negative {
                        // Forget everything that happened inside.
                        while self.stack.len() > from {
                            if let Some(Frame::Restore(r, v)) = self.stack.pop() {
                                self.regs[r as usize] = v;
                            }
                        }
                        false
                    } else {
                        // There is no going back into it, but groups still have to be undone.
                        let mut keep = from;
                        for i in from + 1..self.stack.len() {
                            if let Frame::Restore(..) = self.stack[i] {
                                self.stack[keep] = self.stack[i];
                                keep += 1;
                            }
                        }
                        self.stack.truncate(keep);
                        self.at = at;
                        self.pc = next;
                        continue;
                    }
                }
                Inst::Start(multi) => {
                    self.at == 0 || multi && is_line_end(t.at(self.at as usize - 1) as u32)
                }
                Inst::End(multi) => {
                    self.at == len || multi && is_line_end(t.at(self.at as usize) as u32)
                }
                Inst::Word { not, ignore } => {
                    let fold = ignore && unicode;
                    let before = self.at > 0 && is_word(t.at(self.at as usize - 1), fold);
                    let after = self.at < len && is_word(t.at(self.at as usize), fold);
                    (before != after) != not
                }
                Inst::Ref { list, ignore, back } => {
                    let found = p.refs[list as usize].iter().find_map(|&g| {
                        let (a, b) = (self.regs[g as usize * 2], self.regs[g as usize * 2 + 1]);
                        (a != NONE && b != NONE).then_some((a, b))
                    });
                    match found {
                        None => true,
                        Some((a, b)) => {
                            match same(t, a, b, self.at, ignore, back, unicode, steps) {
                                Some(at) => {
                                    self.at = at;
                                    true
                                }
                                None => false,
                            }
                        }
                    }
                }
                Inst::Match => return Status::Found,
                one => match take(p, t, one, self.at, unicode) {
                    Some(at) => {
                        self.at = at;
                        true
                    }
                    None => false,
                },
            };
            if ok {
                self.pc += 1;
            } else if !self.back(p, t, steps) {
                return Status::NotFound;
            }
        }
    }

    /// Goes back to the last place with another way. Gives false if there is none.
    fn back<S: Source>(&mut self, p: &Program, t: S, steps: &mut usize) -> bool {
        while let Some(f) = self.stack.pop() {
            match f {
                Frame::Restore(r, v) => self.regs[r as usize] = v,
                Frame::Branch(pc, at) => {
                    (self.pc, self.at) = (pc, at);
                    return true;
                }
                Frame::Greedy { pc, low, at } => {
                    let mut at = at - 1;
                    if p.unicode()
                        && at > low
                        && (0xDC00..0xE000).contains(&t.at(at as usize))
                        && (0xD800..0xDC00).contains(&t.at(at as usize - 1))
                    {
                        at -= 1;
                    }
                    if at > low {
                        self.stack.push(Frame::Greedy { pc, low, at });
                    }
                    (self.pc, self.at) = (pc, at);
                    return true;
                }
                Frame::Lazy { pc, at, left } => {
                    if let Some(next) = take(p, t, p.code[pc as usize + 1], at, p.unicode()) {
                        if left > 1 {
                            self.stack.push(Frame::Lazy {
                                pc,
                                at: next,
                                left: if left == u32::MAX { left } else { left - 1 },
                            });
                        }
                        (self.pc, self.at) = (pc + 2, next);
                        return true;
                    }
                }
                Frame::Look(pc, at) => {
                    self.looks.pop();
                    if let Inst::Look {
                        negative: true,
                        next,
                    } = p.code[pc as usize]
                    {
                        (self.pc, self.at) = (next, at);
                        return true;
                    }
                }
            }
            *steps = steps.saturating_sub(1);
        }
        false
    }
}

/// The units of a text. Two types, so that each gets its own fast code.
trait Source: Copy {
    fn len(self) -> usize;
    fn at(self, i: usize) -> u16;
    const WIDE: bool;
}

#[derive(Clone, Copy)]
struct Latin<'a>(&'a [u8]);
#[derive(Clone, Copy)]
struct Wide<'a>(&'a [u16]);

impl Source for Latin<'_> {
    fn len(self) -> usize {
        self.0.len()
    }
    fn at(self, i: usize) -> u16 {
        self.0[i] as u16
    }
    const WIDE: bool = false;
}

impl Source for Wide<'_> {
    fn len(self) -> usize {
        self.0.len()
    }
    fn at(self, i: usize) -> u16 {
        self.0[i]
    }
    const WIDE: bool = true;
}

/// The character at a place and the place after it.
#[inline(always)]
fn forward<S: Source>(t: S, at: u32, unicode: bool) -> Option<(u32, u32)> {
    let i = at as usize;
    if i >= t.len() {
        return None;
    }
    let c = t.at(i) as u32;
    if S::WIDE && unicode && (0xD800..0xDC00).contains(&c) && i + 1 < t.len() {
        let d = t.at(i + 1) as u32;
        if (0xDC00..0xE000).contains(&d) {
            return Some((0x10000 + ((c - 0xD800) << 10) + d - 0xDC00, at + 2));
        }
    }
    Some((c, at + 1))
}

/// The character before a place and its start.
fn backward<S: Source>(t: S, at: u32, unicode: bool) -> Option<(u32, u32)> {
    if at == 0 {
        return None;
    }
    let i = at as usize - 1;
    let d = t.at(i) as u32;
    if S::WIDE && unicode && (0xDC00..0xE000).contains(&d) && i > 0 {
        let c = t.at(i - 1) as u32;
        if (0xD800..0xDC00).contains(&c) {
            return Some((0x10000 + ((c - 0xD800) << 10) + d - 0xDC00, at - 2));
        }
    }
    Some((d, at - 1))
}

/// Takes one character if it fits. Gives the new place.
#[inline(always)]
fn take<S: Source>(p: &Program, t: S, i: Inst, at: u32, unicode: bool) -> Option<u32> {
    let back = matches!(
        i,
        Inst::BackChar(_)
            | Inst::BackCharFold(_)
            | Inst::BackAny
            | Inst::BackDot
            | Inst::BackSet(_)
            | Inst::BackSetFold(_)
    );
    let (c, next) = if back {
        backward(t, at, unicode)?
    } else {
        forward(t, at, unicode)?
    };
    let ok = match i {
        Inst::Char(x) | Inst::BackChar(x) => c == x,
        Inst::CharFold(x) | Inst::BackCharFold(x) => fold::canonical(c, unicode) == x,
        Inst::Any | Inst::BackAny => true,
        Inst::Dot | Inst::BackDot => !is_line_end(c),
        Inst::Set(s) | Inst::BackSet(s) => p.sets[s as usize].has(c),
        Inst::SetFold(s) | Inst::BackSetFold(s) => p.sets[s as usize].has_fold(c, unicode),
        _ => false,
    };
    ok.then_some(next)
}

fn is_word(u: u16, fold: bool) -> bool {
    u < 128 && ((u as u8).is_ascii_alphanumeric() || u == 95) || fold && (u == 0x17F || u == 0x212A)
}

/// Is the text `a..b` here, too? Gives the place after it.
#[allow(clippy::too_many_arguments)]
fn same<S: Source>(
    t: S,
    a: u32,
    b: u32,
    at: u32,
    ignore: bool,
    back: bool,
    unicode: bool,
    steps: &mut usize,
) -> Option<u32> {
    let n = b - a;
    *steps = steps.saturating_sub(n as usize / 4);
    let from = if back { at.checked_sub(n)? } else { at };
    if from + n > t.len() as u32 {
        return None;
    }
    // The group cannot end in the middle of a pair, and neither can this.
    let cuts = |i: u32| {
        i > 0
            && (i as usize) < t.len()
            && (0xDC00..0xE000).contains(&t.at(i as usize))
            && (0xD800..0xDC00).contains(&t.at(i as usize - 1))
    };
    if S::WIDE && unicode && (cuts(from) || cuts(from + n)) {
        return None;
    }
    let (mut i, mut j) = (a, from);
    while i < b {
        if !ignore {
            if t.at(i as usize) != t.at(j as usize) {
                return None;
            }
            i += 1;
            j += 1;
            continue;
        }
        let (x, ni) = forward(t, i, unicode)?;
        let (y, nj) = forward(t, j, unicode)?;
        if x != y && fold::canonical(x, unicode) != fold::canonical(y, unicode) {
            return None;
        }
        (i, j) = (ni, nj);
    }
    Some(if back { from } else { from + n })
}
