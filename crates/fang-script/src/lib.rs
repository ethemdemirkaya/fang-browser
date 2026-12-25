//! Scripts of a page: connects the JavaScript engine to the document.
//!
//! Only the page process uses this, because scripts are hostile. The page itself, with its
//! styles, layout and messages, is behind [`Page`]. It is handed over while scripts run.

mod act;
mod bits;
mod custom;
mod document;
mod dom;
mod element;
mod events;
mod history;
mod host;
mod html;
mod lists;
mod loading;
mod net;
mod node;
mod observe;
mod run;
mod storage;
mod style;
mod table;
#[cfg(test)]
mod tests;
mod timers;
mod window;
mod world;

pub use bits::percent_decoded;
pub use loading::Wish;
pub use net::Blobs;
pub use run::{Press, Scripts, Stroke};

use fang_css::States;
use fang_dom::{Document, NodeId};
use fang_forms::Controls;
use fang_sandbox::web::{Ask, Change, Head, Pairs};
use std::any::Any;
use std::collections::HashMap;
use url::Url;

/// What a script has changed in the document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Touch {
    /// The children of this node.
    Tree(NodeId),
    Attribute(NodeId, String),
    /// The text of a text node or comment.
    Text(NodeId),
    /// What a control holds or shows, or the rules of a style sheet.
    State(NodeId),
}

/// The window, in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub scroll: f32,
    /// Nobody can see the page.
    pub hidden: bool,
    /// Keys go to the page.
    pub active: bool,
}

/// A place on the page.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// The rules of `<style>` elements that scripts have changed. They take the place of the text.
pub type Rules = HashMap<NodeId, Vec<String>>;

/// Everything that scripts need from the page.
pub trait Page: Any {
    fn into_any(self: Box<Self>) -> Box<dyn Any>;

    fn doc(&self) -> &Document;
    fn doc_mut(&mut self) -> &mut Document;
    fn changed(&mut self, touch: Touch);
    /// Nodes that the page still needs, although they may be outside of the document.
    fn holds(&self) -> Vec<NodeId>;
    /// Nodes were freed. Everything that is known about them has to go.
    fn pruned(&mut self);

    fn url(&self) -> &Url;
    /// What other addresses are relative to.
    fn base(&self) -> Url;
    fn referrer(&self) -> &str;
    fn charset(&self) -> &'static str;
    /// The name of the browser as servers see it, and the language of the person.
    fn agent(&self) -> (String, String);

    fn states(&self) -> &dyn States;
    fn controls(&self) -> &Controls;
    /// The document and its controls, to change what is entered.
    fn forms(&mut self) -> (&Document, &mut Controls);
    fn rules(&mut self) -> &mut Rules;

    fn look(&self) -> Look;
    /// The boxes of an element, relative to the start of the page. Lays out if necessary.
    fn areas(&mut self, id: NodeId) -> Vec<Rect>;
    /// The height of the whole page.
    fn height(&mut self) -> f32;
    /// The value of a property after all rules.
    fn style(&mut self, id: NodeId, property: &str) -> Option<String>;
    /// The innermost element at this place of the window.
    fn hit(&mut self, x: f32, y: f32) -> Option<NodeId>;
    fn scroll_to(&mut self, y: f32);
    /// Width, height and whether it is there, for a picture.
    fn picture(&self, id: NodeId) -> Option<(f32, f32, bool)>;

    fn focus(&self) -> Option<NodeId>;
    fn can_focus(&self, id: NodeId) -> bool;
    fn set_focus(&mut self, id: Option<NodeId>);
    /// Does what a click on this element does: opens a link, opens or closes `<details>`, or
    /// lets the person choose a file. `at` is the place in the element.
    fn activate(&mut self, id: NodeId, new_tab: bool);
    /// Whether a form can be sent. If not, the person is told.
    fn check_form(&mut self, form: NodeId, button: Option<NodeId>) -> bool;
    fn send_form(&mut self, form: NodeId, button: Option<NodeId>, at: (i32, i32), new_tab: bool);
    /// Goes to another address. `replace`: this page does not stay in the history.
    fn navigate(&mut self, url: Url, replace: bool, new_tab: bool);

    fn cookies(&mut self) -> String;
    fn set_cookie(&mut self, text: &str);

    /// The page has this address from now on, without being loaded again. The browser keeps the
    /// state for it. `replace`: this is no new step in the history. `false` if the page did
    /// that too often.
    fn step(&mut self, url: Url, state: Option<String>, replace: bool) -> bool;
    /// Goes so many steps back or forward.
    fn go(&mut self, by: i32);

    /// What the origin keeps, for always or for this tab. `None` if it may not.
    fn area(&mut self, always: bool) -> Option<Pairs>;
    fn keep(&mut self, always: bool, change: Change);

    /// Asks for a file. The answer goes to [`Scripts::file`].
    fn load(&mut self, number: u32, wish: Wish, url: Url);
    /// Sends a request. The answer goes to [`Scripts::news`], with the same number.
    fn fetch(&mut self, number: u32, ask: Ask);
    /// Sends a request and waits for the whole answer, but not for long.
    fn fetch_now(&mut self, number: u32, ask: Ask) -> Option<(Head, Vec<u8>)>;
    /// Reads a file that the person chose. The answer comes like that of [`Page::fetch`].
    fn read_file(&mut self, number: u32, file: u32, start: u64, length: u64);
    /// Nobody waits for the answer with this number any more.
    fn abort(&mut self, number: u32);
    /// What a `data:` or `blob:` address holds, with its type.
    fn inside(&self, url: &str) -> Option<(Vec<u8>, String)>;
    fn blobs(&mut self) -> &mut Blobs;
    /// Bytes as text, and whether all of them were valid. `kind` can name the encoding, as in
    /// `Content-Type`. If it starts with `raw`, a byte order mark stays.
    fn decode(&self, bytes: &[u8], kind: &str) -> (String, bool);
    /// The real name of an encoding.
    fn encoding(&self, label: &str) -> Option<String>;
    /// Whether style sheets are on the way that scripts have to wait for.
    fn waits_for_styles(&self) -> bool;
    /// Whether anything is on the way that belongs to the page.
    fn is_loading(&self) -> bool;
    /// Files of elements that arrived since the last call, and whether that worked.
    fn arrived(&mut self) -> Vec<(NodeId, bool)>;

    /// Something for the console.
    fn log(&mut self, text: &str);
}
