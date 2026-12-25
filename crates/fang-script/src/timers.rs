//! `setTimeout`, `setInterval` and `requestAnimationFrame`.

use crate::events::report;
use crate::world::{now, page, world};
use fang_js::{Abrupt, Args, Res, Value, Vm};
use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

/// More timers at a time are refused.
const MAX_TIMERS: usize = 20_000;
/// The shortest time for timers that start each other, as in all browsers.
const NESTED: Duration = Duration::from_millis(4);
/// Timers of pages that nobody sees do not run more often.
const HIDDEN: Duration = Duration::from_secs(1);
/// Longer waits are cut, like the 32 bits of other browsers do.
const MAX_WAIT: f64 = 2_147_483_647.0;

struct Timer {
    at: Instant,
    every: Option<Duration>,
    /// A function, or text to run.
    f: Value,
    args: Vec<Value>,
    depth: u8,
}

#[derive(Default)]
pub(crate) struct Timers {
    all: HashMap<u32, Timer>,
    /// The same ones by time.
    order: BTreeSet<(Instant, u32)>,
    number: u32,
    /// How many timers led to the one that runs now.
    depth: u8,
    /// Functions for the next picture.
    frames: Vec<(u32, Value)>,
    /// Timers of a hidden page ran last.
    ran: Option<Instant>,
}

impl Timers {
    pub fn values(&self, to: &mut Vec<Value>) {
        for timer in self.all.values() {
            to.push(timer.f);
            to.extend(&timer.args);
        }
        to.extend(self.frames.iter().map(|(_, f)| *f));
    }

    /// When the next timer is due.
    pub fn next(&self, hidden: bool) -> Option<Instant> {
        let (at, _) = self.order.first()?;
        let earliest = self.ran.filter(|_| hidden).map(|ran| ran + HIDDEN);
        Some(earliest.map_or(*at, |earliest| earliest.max(*at)))
    }

    pub fn wants_frame(&self) -> bool {
        !self.frames.is_empty()
    }

    /// The timer that is due the longest.
    pub fn due(&self, now: Instant) -> Option<u32> {
        let (at, id) = self.order.first()?;
        (*at <= now).then_some(*id)
    }

    pub fn ran(&mut self, now: Instant) {
        self.ran = Some(now);
    }

    /// A timer or an animation was stopped.
    pub fn was_stopped(&mut self) {
        self.depth = 0;
        self.frames.clear();
    }

    fn remove(&mut self, id: u32) -> Option<Timer> {
        let timer = self.all.remove(&id)?;
        self.order.remove(&(timer.at, id));
        Some(timer)
    }

    fn add(&mut self, id: u32, timer: Timer) {
        self.order.insert((timer.at, id));
        self.all.insert(id, timer);
    }

    fn next_number(&mut self) -> u32 {
        // Zero is never a timer.
        self.number = self.number % (i32::MAX as u32) + 1;
        self.number
    }
}

fn wait(vm: &mut Vm, v: Value) -> Res<Duration> {
    let wait = vm.to_number(v)?;
    let wait = if wait > 0.0 { wait.min(MAX_WAIT) } else { 0.0 };
    Ok(Duration::from_micros((wait * 1000.0) as u64))
}

/// `setTimeout`, and `setInterval` by its name.
pub(crate) fn set(vm: &mut Vm, a: &Args) -> Res<Value> {
    let mut f = vm.arg(a, 0);
    if !vm.is_callable(f) {
        f = Value::str(vm.to_string(f)?);
    }
    let v = vm.arg(a, 1);
    let mut time = wait(vm, v)?;
    let args = vm.args(a).iter().skip(2).copied().collect();
    let repeats = vm.native_name(a) == "setInterval";
    let timers = &mut world(vm).timers;
    if timers.all.len() >= MAX_TIMERS {
        return vm.range_error("too many timers");
    }
    let depth = timers.depth.saturating_add(1);
    if depth > 5 || repeats {
        time = time.max(NESTED);
    }
    let id = timers.next_number();
    let timer = Timer {
        at: Instant::now() + time,
        every: repeats.then_some(time),
        f,
        args,
        depth,
    };
    timers.add(id, timer);
    Ok(Value::int(id as i32))
}

/// Runs a function as a task of its own as soon as possible, for messages between ports.
pub(crate) fn soon(vm: &mut Vm, a: &Args) -> Res<Value> {
    let f = vm.arg(a, 0);
    let timers = &mut world(vm).timers;
    if timers.all.len() >= MAX_TIMERS {
        return vm.range_error("too many tasks");
    }
    let id = timers.next_number();
    let timer = Timer {
        at: Instant::now(),
        every: None,
        f,
        args: Vec::new(),
        depth: 0,
    };
    timers.add(id, timer);
    Ok(Value::UNDEFINED)
}

pub(crate) fn clear(vm: &mut Vm, a: &Args) -> Res<Value> {
    let v = vm.arg(a, 0);
    let id = vm.to_int32(v)?;
    world(vm).timers.remove(id as u32);
    Ok(Value::UNDEFINED)
}

pub(crate) fn request_frame(vm: &mut Vm, a: &Args) -> Res<Value> {
    let f = vm.arg(a, 0);
    if !vm.is_callable(f) {
        return vm.type_error("parameter 1 is not a function");
    }
    let timers = &mut world(vm).timers;
    if timers.frames.len() >= MAX_TIMERS {
        return vm.range_error("too many animation frames");
    }
    let id = timers.next_number();
    timers.frames.push((id, f));
    Ok(Value::int(id as i32))
}

pub(crate) fn cancel_frame(vm: &mut Vm, a: &Args) -> Res<Value> {
    let v = vm.arg(a, 0);
    let id = vm.to_int32(v)? as u32;
    let frames = &mut world(vm).timers.frames;
    // The place stays, because the list may be in use.
    if let Some(frame) = frames.iter_mut().find(|(own, _)| *own == id) {
        frame.1 = Value::UNDEFINED;
    }
    Ok(Value::UNDEFINED)
}

/// Calls something and reports what it throws.
pub(crate) fn call(vm: &mut Vm, f: Value, this: Value, args: &[Value]) -> Res<()> {
    let result = vm.call(f, this, args);
    finish(vm, result)
}

/// Reports what a call threw.
pub(crate) fn finish(vm: &mut Vm, result: Res<Value>) -> Res<()> {
    match result {
        Err(Abrupt::Throw) => {
            let error = vm.take_exception();
            report(vm, error)
        }
        result => result.map(drop),
    }
}

/// Runs one timer.
pub(crate) fn run(vm: &mut Vm, id: u32) -> Res<()> {
    let timers = &mut world(vm).timers;
    let Some(mut timer) = timers.remove(id) else {
        return Ok(());
    };
    let (f, args, depth) = (timer.f, timer.args.clone(), timer.depth);
    if let Some(every) = timer.every {
        let every = if depth > 5 { every.max(NESTED) } else { every };
        timer.at = Instant::now() + every;
        timer.depth = depth.saturating_add(1);
        timers.add(id, timer);
    }
    timers.depth = depth;
    for v in args.iter().chain([&f]) {
        vm.hold(*v);
    }
    let result = if f.is_str() {
        let text = vm.to_text(f)?;
        let name = page(vm).url().to_string();
        let result = vm.run_text(&name, &text);
        finish(vm, result)
    } else {
        let this = Value::obj(vm.global);
        call(vm, f, this, &args)
    };
    world(vm).timers.depth = 0;
    result
}

/// Calls the functions that wait for the next picture.
pub(crate) fn frame(vm: &mut Vm) -> Res<()> {
    let count = world(vm).timers.frames.len();
    let time = Value::num(now(vm));
    for at in 0..count {
        // Another one can take it away until its turn.
        let f = world(vm).timers.frames.get(at).map(|(_, f)| *f);
        let Some(f) = f.filter(|f| !f.is_undefined()) else {
            continue;
        };
        let result = call(vm, f, Value::UNDEFINED, &[time]);
        if result.is_err() {
            world(vm).timers.frames.clear();
            return result;
        }
        crate::run::checkpoint(vm)?;
    }
    world(vm).timers.frames.drain(..count);
    Ok(())
}
