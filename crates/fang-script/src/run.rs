//! Runs scripts: one task at a time, each with an end.

use crate::events::{Init, fire, fire_plain, is_heard, report};
use crate::host::{Link, PageHost};
use crate::loading::{self, Job, Stage, Text, Todo};
use crate::table::{Class, INTERFACES};
use crate::world::{KEEPER, Target, World, page, world, wrap_some};
use crate::{Page, act, bits, history, observe, storage, timers};
use fang_dom::NodeId;
use fang_js::{Abrupt, Interrupter, Limits, Res, Runtime, ScriptError, Value, Vm};
use fang_sandbox::web::{Change, News};
use std::time::{Duration, Instant};
use url::Url;

/// One task may take this long. Then it is stopped.
const TASK: Duration = Duration::from_secs(5);
/// After so many stopped tasks the page does not get more time.
const MAX_STOPS: u32 = 3;
/// How long tasks run after each other before messages are looked at.
const SLICE: Duration = Duration::from_millis(30);
/// The heap of one page.
const MEMORY: usize = 512 << 20;

/// What the mouse did, in CSS pixels of the window.
#[derive(Clone, Copy, Debug, Default)]
pub struct Press {
    pub x: f32,
    pub y: f32,
    pub clicks: u8,
    pub shift: bool,
    pub control: bool,
}

/// A key, with the names of the standard.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stroke<'a> {
    pub key: &'a str,
    pub code: &'a str,
    pub number: u32,
    pub shift: bool,
    pub control: bool,
}

/// The scripts of one page.
pub struct Scripts {
    /// Made when the first script or handler appears.
    runtime: Option<Runtime>,
    /// Until there is a runtime, which has it then.
    world: Option<Box<World>>,
    shared: Link,
    zone: fn(f64) -> i32,
    on: bool,
    stops: u32,
}

type Boxed = Box<dyn Page>;

impl Scripts {
    /// `on`: whether scripts may run at all. `zone` tells the difference of the local time to
    /// UTC in minutes, at a time in milliseconds since 1970.
    pub fn new(on: bool, zone: fn(f64) -> i32) -> Self {
        let shared = Link::default();
        let mut world = Box::new(World::new(shared.clone()));
        world.loading.start(on);
        Self {
            runtime: None,
            world: Some(world),
            shared,
            zone,
            on,
            stops: 0,
        }
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Whether any script has run.
    pub fn is_running(&self) -> bool {
        self.runtime.is_some()
    }

    /// Stops the running script from another thread.
    pub fn interrupter(&self) -> Option<Interrupter> {
        self.runtime.as_ref().map(Runtime::interrupter)
    }

    pub fn memory(&self) -> usize {
        self.runtime.as_ref().map_or(0, Runtime::memory)
    }

    fn world(&mut self) -> &mut World {
        match (&mut self.world, &mut self.runtime) {
            (Some(world), _) => world,
            (None, Some(runtime)) => runtime.data().downcast_mut().expect("it is always there"),
            (None, None) => unreachable!("one of them has it"),
        }
    }

    pub(crate) fn give(&mut self, page: Boxed) {
        self.world().page = Some(page);
    }

    pub(crate) fn take(&mut self) -> Boxed {
        self.world().page.take().expect("it was given")
    }

    /// The engine, if scripts may run.
    fn start(&mut self) -> Option<&mut Runtime> {
        if !self.on {
            return None;
        }
        if let Some(world) = self.world.take() {
            let limits = Limits {
                memory: MEMORY,
                ..Limits::default()
            };
            let host = PageHost {
                shared: self.shared.clone(),
                zone: self.zone,
            };
            let mut runtime = Runtime::new(limits, Box::new(host));
            runtime.add_classes(INTERFACES, Class::Window as u16);
            runtime.set_keeper(KEEPER);
            runtime.set_data(world);
            self.runtime = Some(runtime);
            self.task(bits::install);
        }
        self.runtime.as_mut()
    }

    /// Runs one task. The page must be here.
    pub(crate) fn task<T: Default>(&mut self, f: impl FnOnce(&mut Vm) -> Res<T>) -> T {
        let Some(runtime) = self.start() else {
            return T::default();
        };
        runtime.set_deadline(Some(Instant::now() + TASK));
        runtime.clear_interrupt();
        let result = runtime.enter(|vm| {
            let result = f(vm)?;
            checkpoint(vm)?;
            Ok(result)
        });
        self.ended(result)
    }

    fn ended<T: Default>(&mut self, result: Result<T, ScriptError>) -> T {
        let error = match result {
            Ok(value) => return value,
            Err(error) => error,
        };
        self.world().page().log(&format!("Uncaught {error}"));
        if let ScriptError::Stopped(_) = error {
            self.stops += 1;
            self.world().was_stopped();
            if self.stops >= MAX_STOPS {
                self.world()
                    .page()
                    .log("The scripts of this page were switched off");
                self.on = false;
                self.world().loading.give_up();
            }
        }
        T::default()
    }

    /// Adds text of the page.
    pub fn push(&mut self, text: &str) {
        self.world().loading.push(text);
    }

    /// No more text comes.
    pub fn end(&mut self) {
        self.world().loading.end();
    }

    /// The answer to [`Page::load`]. `None` if that failed.
    pub fn file(&mut self, number: u32, text: Option<String>) {
        self.world().file(number, text);
    }

    /// Part of the answer to [`Page::fetch`] or [`Page::read_file`].
    pub fn news(&mut self, number: u32, news: News) {
        self.world().net.push(number, news);
    }

    /// Requests of scripts that have no whole answer yet.
    pub fn requests(&mut self) -> usize {
        self.world().net.running()
    }

    /// How many steps the tab has, and what a script kept with this one. For a new page.
    pub fn set_history(&mut self, steps: u32, state: Option<String>) {
        let history = &mut self.world().history;
        history.steps = steps;
        history.go(state, false);
    }

    /// The page has another address now, because of a link in it (`new`) or a step in the
    /// history.
    pub fn moved(&mut self, page: Boxed, old: &Url, state: Option<String>, new: bool) -> Boxed {
        self.give(page);
        self.world().history.go(state, new);
        if self.is_heard(None, "popstate") || self.is_heard(None, "hashchange") {
            self.task(|vm| history::moved(vm, old));
        }
        self.take()
    }

    /// Another page of the same origin, at `url`, changed what they both keep.
    pub fn kept(&mut self, page: Boxed, changes: Vec<Change>, url: &str) -> Boxed {
        self.give(page);
        if self.runtime.is_some() {
            self.task(|vm| storage::changed_elsewhere(vm, changes, url));
        }
        self.take()
    }

    /// Whether the page is still being read.
    pub fn is_parsing(&mut self) -> bool {
        self.world().loading.is_parsing()
    }

    /// Whether scripts are on their way.
    pub fn is_waiting(&mut self) -> bool {
        self.world().loading.is_waiting()
    }

    /// Whether the whole page was read, and the scripts that belong to it have run.
    pub fn is_read(&mut self) -> bool {
        self.world().loading.is_read()
    }

    /// Whether scripts wait for any of these events.
    pub fn hears(&mut self, names: &[&str]) -> bool {
        self.on && self.world().hears_any(names)
    }

    pub fn is_complete(&mut self) -> bool {
        self.world().loading.stage == Stage::Complete
    }

    /// Does what is due, for a short time. Then it says when it wants to go on.
    pub fn work(&mut self, page: Boxed) -> (Boxed, Option<Instant>) {
        self.give(page);
        let end = Instant::now() + SLICE;
        let mut wake = None;
        while self.step(&mut wake) {
            if Instant::now() >= end {
                wake = Some(Instant::now());
                break;
            }
        }
        (self.take(), wake)
    }

    /// Does one thing. Gives false if there is nothing to do.
    fn step(&mut self, wake: &mut Option<Instant>) -> bool {
        match loading::next(self.world()) {
            Todo::Run(job, writes) => self.run(job, writes),
            Todo::Map(text) => self.task(|vm| {
                let pairs = bits::import_map(vm, &text)?;
                world(vm).add_map(pairs);
                Ok(())
            }),
            Todo::Read(name, text) => {
                let requests = self.start().map(|runtime| {
                    let module = runtime.parse_module(&name, &text)?;
                    Ok(runtime.module_requests(module))
                });
                let requests = requests.and_then(|result| match result {
                    Ok(requests) => Some(requests),
                    Err(error) => {
                        self.ended::<()>(Err(error));
                        None
                    }
                });
                self.world().module_read(&name, requests);
            }
            Todo::Import(id, name, worked) => {
                let source = if worked {
                    Ok("")
                } else {
                    Err("it did not arrive")
                };
                if let Some(runtime) = self.start() {
                    runtime.set_deadline(Some(Instant::now() + TASK));
                    let result = runtime.finish_import(id, &name, source);
                    self.ended(result);
                    self.task(|_| Ok(()));
                }
            }
            Todo::Interactive => self.stage_changed(),
            Todo::ContentLoaded => {
                if self.is_heard(None, "DOMContentLoaded") {
                    self.task(|vm| {
                        let root = crate::world::root(vm);
                        let init = Init::new(Class::Event).bubbles();
                        fire(vm, Target::Node(root), "DOMContentLoaded", init)
                    });
                }
            }
            Todo::Load => {
                self.stage_changed();
                if self.is_heard(None, "load") {
                    self.task(|vm| fire_plain(vm, Target::Window, "load"));
                }
                if self.is_heard(None, "pageshow") {
                    self.task(|vm| {
                        let init = Init::new(Class::PageTransitionEvent);
                        fire(vm, Target::Window, "pageshow", init)
                    });
                }
            }
            Todo::Arrived(id, worked) => {
                let name = if worked { "load" } else { "error" };
                if self.is_heard(Some(id), name) {
                    self.task(|vm| loading::ended(vm, id, worked));
                }
            }
            Todo::Wait => {
                let pause = std::mem::take(&mut self.world().net.pause);
                let ran = !pause && self.run_news();
                return ran || self.run_timer(wake) || pause && self.run_news();
            }
        }
        true
    }

    fn run(&mut self, job: Job, writes: bool) {
        let Text::Module(name) = &job.text else {
            return self.task(|vm| loading::run(vm, job, writes));
        };
        let mut worked = self.world().loading.is_there(name);
        let Some(runtime) = self.start() else { return };
        runtime.set_deadline(Some(Instant::now() + TASK));
        // It was read before, so there is no need for the text.
        if worked {
            let result = runtime.run_module(name, "").map(drop);
            worked = result.is_ok();
            self.ended(result);
        }
        self.task(|vm| match job.is_file {
            true => loading::ended(vm, job.node, worked),
            false => Ok(()),
        });
    }

    fn stage_changed(&mut self) {
        if self.is_heard(None, "readystatechange") {
            self.task(|vm| {
                let root = crate::world::root(vm);
                fire_plain(vm, Target::Node(root), "readystatechange")
            });
        }
    }

    /// Tells about a part of the answer to a request.
    fn run_news(&mut self) -> bool {
        let net = &mut self.world().net;
        let Some((id, news)) = net.next() else {
            return false;
        };
        net.pause = true;
        self.task(|vm| crate::net::tell(vm, id, news));
        true
    }

    fn run_timer(&mut self, wake: &mut Option<Instant>) -> bool {
        let now = Instant::now();
        let world = self.world();
        let hidden = world.page().look().hidden;
        *wake = world.timers.next(hidden);
        if wake.is_none_or(|at| at > now) || self.runtime.is_none() {
            return false;
        }
        // Those that are due while a hidden page may run, all run.
        let mut count = 0;
        while let Some(id) = self.world().timers.due(now) {
            self.task(|vm| timers::run(vm, id));
            count += 1;
            if count >= 1000 || now.elapsed() > SLICE {
                break;
            }
        }
        if hidden {
            self.world().timers.ran(now);
        }
        true
    }

    /// Whether anybody waits for an event. `None` means the window or the document.
    fn is_heard(&mut self, target: Option<NodeId>, name: &str) -> bool {
        self.on && is_heard(self.world(), target, name)
    }

    /// Whether a picture is wanted for `requestAnimationFrame` or for observers.
    pub fn wants_frame(&mut self) -> bool {
        if !self.on || self.runtime.is_none() {
            return false;
        }
        let world = self.world();
        world.timers.wants_frame() || world.frame_asked
    }

    /// Whether [`Scripts::frame`] would do anything.
    pub fn has_frame(&mut self) -> bool {
        self.wants_frame() || self.runtime.is_some() && self.world().frame_hook.is_some()
    }

    /// Comes before each picture: animations, and observers that look at the layout.
    pub fn frame(&mut self, page: Boxed) -> Boxed {
        self.give(page);
        if self.wants_frame() {
            self.world().frame_asked = false;
            self.task(timers::frame);
        }
        if let Some(f) = self.world().frame_hook {
            self.task(|vm| timers::call(vm, f, Value::UNDEFINED, &[]));
        }
        self.take()
    }

    /// Sends an event of the window or the document, such as `resize`.
    pub fn tell(&mut self, page: Boxed, name: &str) -> Boxed {
        self.give(page);
        if self.is_heard(None, name) {
            let of_document = matches!(name, "visibilitychange" | "scroll");
            self.task(|vm| {
                let target = match of_document {
                    true => Target::Node(crate::world::root(vm)),
                    false => Target::Window,
                };
                let mut init = Init::new(Class::Event);
                init.bubbles = of_document;
                fire(vm, target, name, init)
            });
        }
        self.take()
    }

    /// The page goes away. Gives false if it asks to stay.
    pub fn leave(&mut self, page: Boxed) -> Boxed {
        let page = self.tell(page, "pagehide");
        self.tell(page, "unload")
    }

    fn act(&mut self, page: Boxed, f: impl FnOnce(&mut Vm) -> Res<bool>) -> (Boxed, bool) {
        self.give(page);
        let allowed = !self.on || self.task(|vm| f(vm).map(Allowed)).0;
        (self.take(), allowed)
    }

    /// A button of the mouse went down. Gives false if the page does not want the usual to
    /// happen. The same goes for the functions below.
    pub fn press(&mut self, page: Boxed, press: Press) -> (Boxed, bool) {
        self.act(page, |vm| act::press(vm, press))
    }

    /// The button went up. The click that belongs to it comes from [`Scripts::click`].
    pub fn release(&mut self, page: Boxed, press: Press) -> (Boxed, bool) {
        self.act(page, |vm| act::release(vm, press))
    }

    /// The mouse is at another place. Does nothing if nobody listens.
    pub fn point(&mut self, page: Boxed, press: Option<Press>, moved: bool) -> Boxed {
        self.give(page);
        let names = [
            "mousemove",
            "mouseover",
            "mouseout",
            "mouseenter",
            "mouseleave",
            "pointermove",
            "pointerover",
            "pointerout",
            "pointerenter",
            "pointerleave",
        ];
        let world = self.world();
        if world.hears_any(&names) && self.on {
            self.task(|vm| act::point(vm, press, moved));
        }
        self.take()
    }

    /// Clicks on an element and does what that means.
    pub fn click(&mut self, page: Boxed, id: NodeId, press: Press) -> Boxed {
        self.act(page, |vm| act::click(vm, id, press)).0
    }

    pub fn key(&mut self, page: Boxed, stroke: Stroke) -> (Boxed, bool) {
        self.act(page, |vm| act::key(vm, stroke))
    }

    /// Text is about to be written into the field with the focus.
    pub fn before_text(&mut self, page: Boxed, text: &str) -> (Boxed, bool) {
        self.act(page, |vm| act::before_text(vm, text))
    }

    /// The person changed what a control holds. `done`: this change is complete.
    pub fn edited(&mut self, page: Boxed, id: NodeId, text: Option<&str>, done: bool) -> Boxed {
        self.act(page, |vm| act::edited(vm, id, text, done)).0
    }

    /// The person is done with the field that has the focus, although it keeps the focus.
    pub fn entered(&mut self, page: Boxed) -> Boxed {
        self.act(page, |vm| act::entered(vm).map(|()| true)).0
    }

    /// Tells the page about a new focus, if there is one.
    pub fn focus_moved(&mut self, page: Boxed) -> Boxed {
        self.give(page);
        let world = self.world();
        let focus = world.page().focus();
        let is_new = world.focused != focus;
        if is_new && self.on {
            self.task(act::focus_moved);
        }
        self.take()
    }

    pub fn submit(
        &mut self,
        page: Boxed,
        form: NodeId,
        button: Option<NodeId>,
        press: Press,
    ) -> Boxed {
        self.act(page, |vm| act::submit(vm, form, button, press, true))
            .0
    }

    /// Frees what nobody needs any more. For pages that wait or are hidden.
    pub fn rest(&mut self, page: Boxed) -> Boxed {
        self.give(page);
        if let Some(runtime) = &mut self.runtime {
            runtime.collect_garbage();
        }
        self.take()
    }

    /// Whether so much was made since the last collection that another one helps.
    pub fn is_dirty(&mut self) -> bool {
        self.runtime.is_some() && self.world().made > 0
    }
}

/// An event whose task was stopped does not keep the usual from happening.
struct Allowed(bool);

impl Default for Allowed {
    fn default() -> Self {
        Self(true)
    }
}

/// Runs what waits for the end of the running script: promises and observers.
pub(crate) fn checkpoint(vm: &mut Vm) -> Res<()> {
    if std::mem::replace(&mut world(vm).checking, true) {
        return Ok(());
    }
    let result = run_waiting(vm);
    world(vm).checking = false;
    result
}

fn run_waiting(vm: &mut Vm) -> Res<()> {
    loop {
        loop {
            match vm.next_job() {
                Ok(true) => {}
                Ok(false) => break,
                Err(Abrupt::Throw) => {
                    let error = vm.take_exception();
                    report(vm, error)?;
                }
                Err(stop) => return Err(stop),
            }
        }
        if !observe::tell(vm)? {
            break;
        }
    }
    vm.report_rejections();
    let rejected = std::mem::take(&mut world(vm).shared.borrow_mut().rejected);
    for (promise, reason) in rejected {
        vm.hold(promise);
        vm.hold(reason);
        let init = Init::new(Class::PromiseRejectionEvent)
            .cancelable()
            .with("promise", promise)
            .with("reason", reason);
        if fire(vm, Target::Window, "unhandledrejection", init)? {
            let info = vm.error_info(reason);
            page(vm).log(&format!("Uncaught (in promise) {info}"));
        }
    }
    let focus = page(vm).focus();
    // Keeps the object of the focus alive, so that `activeElement` stays the same.
    wrap_some(vm, focus);
    Ok(())
}
