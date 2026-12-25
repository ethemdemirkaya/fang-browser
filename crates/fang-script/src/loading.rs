//! The order in which a page is read and its scripts run.
//!
//! [`next`] only decides; `run.rs` does it, because only then the engine is needed.

use crate::Touch;
use crate::dom::is_connected;
use crate::events::{Init, fire};
use crate::table::Class;
use crate::world::{Target, World, doc, page, world};
use fang_dom::{Document, Element, Namespace, NodeId};
use fang_html::{Parser, Progress};
use fang_js::{Abrupt, ImportId, Res, Vm};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use url::Url;

/// Scripts of one page. More are not loaded.
const MAX_SCRIPTS: usize = 5000;
const MAX_MODULES: usize = 5000;
/// Calls of `document.write` inside each other, through scripts that they write.
const MAX_WRITES: u32 = 20;

/// The kind of a file that scripts ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wish {
    Script,
    /// Needs the permission of the other site, and is sent without cookies.
    Module,
}

/// How far the page is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Stage {
    #[default]
    Loading,
    Interactive,
    Complete,
}

#[derive(Clone, Debug)]
pub(crate) enum Text {
    Here(Arc<str>),
    Waits(u32),
    Failed,
    /// The name of a module that is loaded with everything it needs.
    Module(String),
}

/// A script whose turn comes.
#[derive(Debug)]
pub(crate) struct Job {
    pub node: NodeId,
    pub text: Text,
    /// For messages.
    pub name: String,
    /// Tell the element about the end.
    pub is_file: bool,
}

enum Module {
    Waits,
    /// The modules that it needs.
    Here(Vec<String>),
    Failed,
}

#[derive(Default)]
pub(crate) struct Loading {
    parser: Option<Parser>,
    pub stage: Stage,
    /// `DOMContentLoaded` was sent.
    content_loaded: bool,
    /// The parser waits for this one.
    blocking: Option<Job>,
    deferred: VecDeque<Job>,
    /// Those that run as soon as they are there, and those that keep their order.
    soon: Vec<Job>,
    ordered: VecDeque<Job>,
    /// Scripts in the page that a script has put there, which run at once.
    now: VecDeque<Job>,
    /// Scripts that have started, or never will.
    started: HashSet<NodeId>,
    /// `async` was set to false.
    pub in_order: HashSet<NodeId>,
    /// Those that a script has made.
    pub made: HashSet<NodeId>,
    modules: HashMap<String, Module>,
    /// Modules that arrived and have to be read.
    arrived: Vec<(String, Arc<str>)>,
    imports: Vec<(ImportId, String)>,
    /// Texts of import maps.
    maps: VecDeque<String>,
    /// The parser has something new to read.
    fed: bool,
    /// Events for elements.
    pub events: VecDeque<(NodeId, bool)>,
    files: HashMap<u32, String>,
    number: u32,
    /// The parser is inside a script that may write.
    writes: bool,
    depth: u32,
}

/// What has to be done next.
#[derive(Debug)]
pub(crate) enum Todo {
    Run(Job, bool),
    Map(String),
    /// Read the text of a module.
    Read(String, Arc<str>),
    Import(ImportId, String, bool),
    /// `readystatechange`, now that the page is complete.
    Interactive,
    ContentLoaded,
    Load,
    /// A file of this element arrived or failed.
    Arrived(NodeId, bool),
    Wait,
}

/// Names for classic scripts in `type`.
const CLASSIC: &[&str] = &[
    "application/ecmascript",
    "application/javascript",
    "application/x-ecmascript",
    "application/x-javascript",
    "text/ecmascript",
    "text/javascript",
    "text/javascript1.0",
    "text/javascript1.1",
    "text/javascript1.2",
    "text/javascript1.3",
    "text/javascript1.4",
    "text/javascript1.5",
    "text/jscript",
    "text/livescript",
    "text/x-ecmascript",
    "text/x-javascript",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Classic,
    Module,
    Map,
}

fn kind_of(element: &Element) -> Option<Kind> {
    let kind = match (element.attr("type"), element.attr("language")) {
        (Some(""), _) | (None, None | Some("")) => return Some(Kind::Classic),
        (Some(kind), _) => kind.trim().to_ascii_lowercase(),
        (None, Some(language)) => format!("text/{}", language.to_ascii_lowercase()),
    };
    match kind.as_str() {
        "module" => Some(Kind::Module),
        "importmap" => Some(Kind::Map),
        kind => CLASSIC.contains(&kind).then_some(Kind::Classic),
    }
}

pub(crate) fn is_script(doc: &Document, id: NodeId) -> bool {
    doc.element(id)
        .is_some_and(|e| &*e.name == "script" && e.namespace == Namespace::Html)
}

impl Loading {
    pub fn start(&mut self, scripting: bool) {
        *self = Self {
            parser: Some(Parser::new(scripting)),
            number: self.number,
            ..Self::default()
        };
    }

    pub fn push(&mut self, text: &str) {
        if let Some(parser) = &mut self.parser {
            parser.push(text);
            self.fed = true;
        }
    }

    pub fn end(&mut self) {
        if let Some(parser) = &mut self.parser {
            parser.end();
            self.fed = true;
        }
    }

    pub fn is_read(&self) -> bool {
        self.content_loaded
    }

    pub fn is_parsing(&self) -> bool {
        self.parser.is_some()
    }

    /// Whether scripts wait for a file, so that the page can still change a lot.
    pub fn is_waiting(&self) -> bool {
        let waits = |job: &Job| !self.is_ready(job);
        self.blocking.is_some()
            || self
                .deferred
                .iter()
                .chain(&self.ordered)
                .chain(&self.soon)
                .any(waits)
            || !self.imports.is_empty()
    }

    /// Forgets all scripts, because they are not wanted any more.
    pub fn give_up(&mut self) {
        self.blocking = None;
        self.deferred.clear();
        self.soon.clear();
        self.ordered.clear();
        self.now.clear();
        self.arrived.clear();
        self.imports.clear();
        self.writes = false;
    }

    /// Nodes that must stay.
    pub fn holds(&self) -> Vec<NodeId> {
        let jobs = (self.deferred.iter().chain(&self.soon))
            .chain(&self.ordered)
            .chain(&self.now)
            .chain(&self.blocking);
        let jobs = jobs.map(|job| job.node);
        let events = self.events.iter().map(|(id, _)| *id);
        let parser = self.parser.iter().flat_map(Parser::holds);
        parser.chain(jobs).chain(events).collect()
    }

    pub fn prune(&mut self, doc: &Document) {
        self.started.retain(|id| doc.contains(*id));
        self.in_order.retain(|id| doc.contains(*id));
        self.made.retain(|id| doc.contains(*id));
    }

    /// Whether a script made this script element, so that it does not wait for others.
    pub fn is_made(&self, id: NodeId) -> bool {
        self.made.contains(&id)
    }

    /// A copy of a script that has started does not start either.
    pub fn copied(&mut self, from: NodeId, to: NodeId) {
        if self.started.contains(&from) {
            self.started.insert(to);
        }
    }

    fn is_ready(&self, job: &Job) -> bool {
        match &job.text {
            Text::Waits(_) => false,
            Text::Module(name) => self.is_complete(name),
            _ => true,
        }
    }

    /// Whether a module and all that it needs are there, or will never be.
    fn is_complete(&self, name: &str) -> bool {
        let mut seen = HashSet::new();
        let mut todo = vec![name];
        while let Some(name) = todo.pop() {
            if !seen.insert(name) {
                continue;
            }
            match self.modules.get(name) {
                Some(Module::Waits) => return false,
                Some(Module::Here(needs)) => todo.extend(needs.iter().map(String::as_str)),
                Some(Module::Failed) | None => {}
            }
        }
        true
    }

    /// Whether this module was read.
    pub fn is_there(&self, name: &str) -> bool {
        matches!(self.modules.get(name), Some(Module::Here(_)))
    }

    /// The script that wrote into the page was stopped.
    pub fn was_stopped(&mut self) {
        (self.writes, self.depth) = (false, 0);
        if let Some(parser) = &mut self.parser {
            parser.leave_script(None);
        }
    }

    fn file(&mut self, number: u32, text: Option<String>) {
        let text: Option<Arc<str>> = text.map(Into::into);
        if let Some(name) = self.files.remove(&number) {
            match text {
                Some(text) => self.arrived.push((name, text)),
                None => {
                    self.modules.insert(name, Module::Failed);
                }
            }
            return;
        }
        let jobs = (self.deferred.iter_mut().chain(&mut self.soon))
            .chain(&mut self.ordered)
            .chain(&mut self.blocking);
        for job in jobs {
            if matches!(job.text, Text::Waits(own) if own == number) {
                job.text = text.clone().map_or(Text::Failed, Text::Here);
            }
        }
    }
}

impl World {
    pub fn file(&mut self, number: u32, text: Option<String>) {
        self.loading.file(number, text);
    }

    fn load(&mut self, wish: Wish, url: Url) -> u32 {
        self.loading.number += 1;
        let number = self.loading.number;
        self.page().load(number, wish, url);
        number
    }

    fn load_module(&mut self, name: &str) {
        if self.loading.modules.contains_key(name) {
            return;
        }
        let url = Url::parse(name).ok();
        let url = url.filter(|_| self.loading.modules.len() < MAX_MODULES);
        let state = match url {
            Some(url) => {
                let number = self.load(Wish::Module, url);
                self.loading.files.insert(number, name.to_owned());
                Module::Waits
            }
            None => Module::Failed,
        };
        self.loading.modules.insert(name.to_owned(), state);
    }

    /// The text of a module was read, and this is what it asks for.
    pub fn module_read(&mut self, name: &str, requests: Option<Vec<String>>) {
        let Some(requests) = requests else {
            self.loading.modules.insert(name.to_owned(), Module::Failed);
            return;
        };
        let shared = self.shared.clone();
        let needs = requests.iter();
        let needs = needs.filter_map(|request| shared.borrow().resolve(request, name).ok());
        let needs: Vec<_> = needs.collect();
        for need in &needs {
            self.load_module(need);
        }
        let state = Module::Here(needs);
        self.loading.modules.insert(name.to_owned(), state);
    }

    /// Finds out what kind of script this is and when its turn is. Gives it back if it runs
    /// at once.
    fn prepare(&mut self, id: NodeId, by_parser: bool) -> Option<Job> {
        let page = self.page.as_ref()?;
        let doc = page.doc();
        let element = doc.element(id)?;
        if self.loading.started.contains(&id) || !is_connected(doc, id) {
            return None;
        }
        let src = element.attr("src").map(str::trim);
        let text = match src {
            None => doc.text(id),
            Some(_) => String::new(),
        };
        if src.is_none() && text.is_empty() {
            return None;
        }
        let kind = kind_of(element)?;
        let has = |name| element.attr(name).is_some();
        let (is_async, is_deferred) = (has("async"), has("defer"));
        let is_old = has("nomodule") && kind == Kind::Classic;
        let src = src.map(|src| page.base().join(src).ok().filter(|_| !src.is_empty()));
        let own = page.url().to_string();
        let runs_soon = is_async || !by_parser && !self.loading.in_order.contains(&id);
        let is_full = self.loading.started.len() >= MAX_SCRIPTS;
        self.loading.started.insert(id);
        if is_old || is_full {
            return None;
        }
        if kind == Kind::Map {
            self.loading.maps.push_back(text);
            return None;
        }
        let is_file = src.is_some();
        let url = match src {
            Some(Some(url)) if can_be_at(&url) => Some(url),
            Some(_) => {
                self.loading.events.push_back((id, false));
                return None;
            }
            None => None,
        };
        let name = url.as_ref().map_or(own.clone(), Url::to_string);
        let text = match (kind, url) {
            (Kind::Module, Some(url)) => {
                self.load_module(url.as_str());
                Text::Module(url.into())
            }
            (Kind::Module, None) => {
                let count = self.loading.started.len();
                let name = format!("{own}#script-{count}");
                self.shared.borrow_mut().inline.insert(name.clone(), own);
                self.loading.modules.insert(name.clone(), Module::Waits);
                self.loading.arrived.push((name.clone(), text.into()));
                Text::Module(name)
            }
            (_, Some(url)) => Text::Waits(self.load(Wish::Script, url)),
            (_, None) => Text::Here(text.into()),
        };
        let job = Job {
            node: id,
            text,
            name,
            is_file,
        };
        let loading = &mut self.loading;
        if kind == Kind::Module {
            match (runs_soon, by_parser) {
                (true, _) => loading.soon.push(job),
                (_, true) => loading.deferred.push_back(job),
                _ => loading.ordered.push_back(job),
            }
        } else if !is_file {
            return Some(job);
        } else if runs_soon {
            loading.soon.push(job);
        } else if !by_parser {
            loading.ordered.push_back(job);
        } else if is_deferred {
            loading.deferred.push_back(job);
        } else {
            return Some(job);
        }
        None
    }

    pub fn add_map(&mut self, pairs: Vec<(String, String)>) {
        let Some(page) = &self.page else { return };
        let base = page.base();
        let shared = &mut *self.shared.borrow_mut();
        for (name, to) in pairs {
            let relative = ["/", "./", "../"]
                .iter()
                .any(|start| name.starts_with(start));
            let name = match base.join(&name) {
                Ok(url) if relative => url.into(),
                _ => name,
            };
            if let Ok(to) = base.join(&to) {
                shared.names.push((name, to.into()));
            }
        }
        shared
            .names
            .sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
    }
}

/// Decides what comes next. Reads more of the page if nothing else is due.
pub(crate) fn next(world: &mut World) -> Todo {
    loop {
        let (blocked, is_loading) = match &world.page {
            Some(page) => (page.waits_for_styles(), page.is_loading()),
            None => return Todo::Wait,
        };
        let imports = std::mem::take(&mut world.shared.borrow_mut().imports);
        for (id, name) in imports {
            world.load_module(&name);
            world.loading.imports.push((id, name));
        }
        let arrived = world.page().arrived();
        world.loading.events.extend(arrived);
        let loading = &mut world.loading;
        if let Some(text) = loading.maps.pop_front() {
            return Todo::Map(text);
        }
        if let Some((id, worked)) = loading.events.pop_front() {
            return Todo::Arrived(id, worked);
        }
        if let Some((name, text)) = loading.arrived.pop() {
            return Todo::Read(name, text);
        }
        if let Some(at) = (loading.imports.iter()).position(|(_, name)| loading.is_complete(name)) {
            let (id, name) = loading.imports.remove(at);
            let failed = matches!(loading.modules.get(&name), Some(Module::Failed));
            return Todo::Import(id, name, !failed);
        }
        if let Some(at) = loading.soon.iter().position(|job| loading.is_ready(job)) {
            return Todo::Run(loading.soon.remove(at), false);
        }
        if (loading.ordered.front()).is_some_and(|job| loading.is_ready(job))
            && let Some(job) = loading.ordered.pop_front()
        {
            return Todo::Run(job, false);
        }
        if let Some(job) = loading.blocking.take() {
            if !blocked && loading.is_ready(&job) {
                return Todo::Run(job, true);
            }
            loading.blocking = Some(job);
            return Todo::Wait;
        }
        if let Some(parser) = &mut loading.parser {
            if !std::mem::take(&mut loading.fed) {
                return Todo::Wait;
            }
            let page = world.page.as_mut().expect("it was just there");
            let progress = parser.run(page.doc_mut());
            let root = page.doc().root();
            page.changed(Touch::Tree(root));
            world.version += 1;
            match progress {
                Progress::Wait => return Todo::Wait,
                Progress::Script(id) => {
                    loading.fed = true;
                    let job = world.prepare(id, true);
                    world.loading.blocking = job;
                    continue;
                }
                Progress::Done => {
                    loading.parser = None;
                    loading.stage = Stage::Interactive;
                    return Todo::Interactive;
                }
            }
        }
        if !loading.content_loaded {
            match loading.deferred.pop_front() {
                None => {
                    loading.content_loaded = true;
                    return Todo::ContentLoaded;
                }
                Some(job) if !blocked && loading.is_ready(&job) => return Todo::Run(job, false),
                Some(job) => loading.deferred.push_front(job),
            }
            return Todo::Wait;
        }
        let waits = !loading.soon.is_empty() || !loading.ordered.is_empty() || is_loading;
        if loading.stage == Stage::Interactive && !waits {
            loading.stage = Stage::Complete;
            return Todo::Load;
        }
        return Todo::Wait;
    }
}

/// Runs a classic script. `writes`: it can write into the page.
pub(crate) fn run(vm: &mut Vm, job: Job, writes: bool) -> Res<()> {
    let Job {
        node,
        text,
        name,
        is_file,
    } = job;
    let Text::Here(text) = text else {
        return ended(vm, node, false);
    };
    let before_script = world(vm).script.replace(node);
    let loading = &mut world(vm).loading;
    let before = loading.parser.as_mut().filter(|_| writes);
    let before = before.and_then(Parser::enter_script);
    let could_write = std::mem::replace(&mut loading.writes, writes);
    let result = vm.run_text(&name, &text);
    let loading = &mut world(vm).loading;
    loading.writes = could_write;
    if let Some(parser) = loading.parser.as_mut().filter(|_| writes) {
        parser.leave_script(before);
    }
    world(vm).script = before_script;
    if let Err(stop) = result {
        let Abrupt::Throw = stop else {
            return Err(stop);
        };
        let error = vm.take_exception();
        crate::events::report(vm, error)?;
    }
    if vm.is_idle() {
        crate::run::checkpoint(vm)?;
    }
    if is_file {
        ended(vm, node, true)
    } else {
        Ok(())
    }
}

/// Tells a script element, or another one with a file, how that went.
pub(crate) fn ended(vm: &mut Vm, id: NodeId, worked: bool) -> Res<()> {
    if doc(vm).contains(id) {
        let name = if worked { "load" } else { "error" };
        fire(vm, Target::Node(id), name, Init::new(Class::Event))?;
    }
    Ok(())
}

/// A script came into the page through another one.
pub(crate) fn inserted(vm: &mut Vm, id: NodeId) {
    if let Some(job) = world(vm).prepare(id, false) {
        world(vm).loading.now.push_back(job);
    }
}

/// Runs the scripts from [`inserted`].
pub(crate) fn run_inserted(vm: &mut Vm) -> Res<()> {
    while let Some(job) = world(vm).loading.now.pop_front() {
        vm.tick(100)?;
        run(vm, job, false)?;
    }
    Ok(())
}

/// Makes sure that the scripts in a tree never run, because they came as text.
pub(crate) fn disarm(vm: &mut Vm, top: NodeId) {
    let world = world(vm);
    let Some(page) = &world.page else { return };
    let doc = page.doc();
    let mut todo = vec![top];
    while let Some(top) = todo.pop() {
        for id in doc.subtree(top) {
            if is_script(doc, id) {
                world.loading.started.insert(id);
            }
            todo.extend(doc.template_contents(id));
        }
    }
}

/// `document.write`. Only works while the page is read, like in browsers for most scripts.
pub(crate) fn write(vm: &mut Vm, text: &str) -> Res<()> {
    let own = &mut world(vm).loading;
    if own.parser.is_none() || !own.writes || own.depth >= MAX_WRITES {
        page(vm).log("document.write was ignored, because the page is already complete");
        return Ok(());
    }
    own.depth += 1;
    let result = write_now(vm, text);
    world(vm).loading.depth -= 1;
    result
}

fn write_now(vm: &mut Vm, text: &str) -> Res<()> {
    vm.charge(text.len());
    vm.tick(text.len())?;
    if let Some(parser) = &mut world(vm).loading.parser {
        parser.write(text);
    }
    world(vm).loading.fed = true;
    loop {
        let world = world(vm);
        // A script that was written before has to run first.
        if world.loading.blocking.is_some() {
            return Ok(());
        }
        let (Some(parser), Some(page)) = (&mut world.loading.parser, &mut world.page) else {
            return Ok(());
        };
        let progress = parser.run(page.doc_mut());
        world.version += 1;
        let root = page.doc().root();
        page.changed(Touch::Tree(root));
        let Progress::Script(id) = progress else {
            return Ok(());
        };
        let Some(job) = world.prepare(id, true) else {
            continue;
        };
        if matches!(job.text, Text::Here(_)) {
            run(vm, job, true)?;
        } else {
            world.loading.blocking = Some(job);
        }
    }
}

/// Whether a script can be there.
fn can_be_at(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https" | "data" | "blob")
}
