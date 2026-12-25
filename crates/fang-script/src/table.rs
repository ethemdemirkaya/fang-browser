//! All classes that scripts see, and which one an element has.

use crate::{
    custom, document, element, events, history, html, lists, node, observe, storage, style, window,
};
use fang_dom::{Element, Namespace};
use fang_js::{Interface, Member, getter};

const NONE: &[Member] = &[];

macro_rules! classes {
    ($($class:ident: $made:expr,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(u16)]
        pub(crate) enum Class {
            $($class,)*
        }

        pub(crate) static INTERFACES: &[Interface] = &[$($made,)*];
        const ALL: &[Class] = &[$(Class::$class,)*];
    };
}

const fn under(class: Class) -> Option<u16> {
    Some(class as u16)
}

const fn with_statics(class: Interface, statics: &'static [Member]) -> Interface {
    Interface { statics, ..class }
}

#[rustfmt::skip]
classes! {
    EventTarget: Interface::with("EventTarget", None, 0, events::NEW_TARGET, events::TARGET),
    Window: Interface::new("Window", under(Class::EventTarget), window::WINDOW),
    Node: with_statics(Interface::new("Node", under(Class::EventTarget), node::NODE),
        node::STATICS),
    Document: Interface::with("Document", under(Class::Node),
        0, document::construct, document::DOCUMENT),
    HTMLDocument: Interface::new("HTMLDocument", under(Class::Document), NONE),
    DocumentFragment: Interface::with("DocumentFragment", under(Class::Node),
        0, node::MAKE, document::FRAGMENT),
    DocumentType: Interface::new("DocumentType", under(Class::Node), node::DOCTYPE),
    CharacterData: Interface::new("CharacterData", under(Class::Node), node::DATA),
    Text: Interface::with("Text", under(Class::CharacterData), 0, node::MAKE, node::TEXT),
    Comment: Interface::with("Comment", under(Class::CharacterData), 0, node::MAKE, NONE),
    ProcessingInstruction: Interface::new("ProcessingInstruction", under(Class::CharacterData),
        node::INSTRUCTION),
    Attr: Interface::new("Attr", under(Class::Node), element::ATTRIBUTE),
    Element: Interface::new("Element", under(Class::Node), element::ELEMENT),
    HTMLElement: Interface::with("HTMLElement", under(Class::Element),
        0, custom::construct, html::ELEMENT),
    HTMLMediaElement: Interface::with("HTMLMediaElement", under(Class::HTMLElement),
        0, custom::construct, html::MEDIA),
    HTMLAnchorElement: Interface::with("HTMLAnchorElement", under(Class::HTMLElement),
        0, custom::construct, html::ANCHOR),
    HTMLAreaElement: Interface::with("HTMLAreaElement", under(Class::HTMLElement),
        0, custom::construct, html::ANCHOR),
    HTMLAudioElement: Interface::with("HTMLAudioElement", under(Class::HTMLMediaElement),
        0, custom::construct, NONE),
    HTMLBaseElement: Interface::with("HTMLBaseElement", under(Class::HTMLElement),
        0, custom::construct, html::BASE),
    HTMLBodyElement: Interface::with("HTMLBodyElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLBRElement: Interface::with("HTMLBRElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLButtonElement: Interface::with("HTMLButtonElement", under(Class::HTMLElement),
        0, custom::construct, html::BUTTON),
    HTMLCanvasElement: Interface::with("HTMLCanvasElement", under(Class::HTMLElement),
        0, custom::construct, html::CANVAS),
    HTMLDataListElement: Interface::with("HTMLDataListElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLDataElement: Interface::with("HTMLDataElement", under(Class::HTMLElement),
        0, custom::construct, html::DATA),
    HTMLDetailsElement: Interface::with("HTMLDetailsElement", under(Class::HTMLElement),
        0, custom::construct, html::DETAILS),
    HTMLDialogElement: Interface::with("HTMLDialogElement", under(Class::HTMLElement),
        0, custom::construct, html::DIALOG),
    HTMLDivElement: Interface::with("HTMLDivElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLDListElement: Interface::with("HTMLDListElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLEmbedElement: Interface::with("HTMLEmbedElement", under(Class::HTMLElement),
        0, custom::construct, html::EMBED),
    HTMLFieldSetElement: Interface::with("HTMLFieldSetElement", under(Class::HTMLElement),
        0, custom::construct, html::FIELDSET),
    HTMLFontElement: Interface::with("HTMLFontElement", under(Class::HTMLElement),
        0, custom::construct, html::FONT),
    HTMLFormElement: Interface::with("HTMLFormElement", under(Class::HTMLElement),
        0, custom::construct, html::FORM),
    HTMLFrameSetElement: Interface::with("HTMLFrameSetElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLHeadElement: Interface::with("HTMLHeadElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLHeadingElement: Interface::with("HTMLHeadingElement", under(Class::HTMLElement),
        0, custom::construct, html::HEADING),
    HTMLHRElement: Interface::with("HTMLHRElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLHtmlElement: Interface::with("HTMLHtmlElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLIFrameElement: Interface::with("HTMLIFrameElement", under(Class::HTMLElement),
        0, custom::construct, html::FRAME),
    HTMLImageElement: Interface::with("HTMLImageElement", under(Class::HTMLElement),
        0, custom::construct, html::IMAGE),
    HTMLInputElement: Interface::with("HTMLInputElement", under(Class::HTMLElement),
        0, custom::construct, html::INPUT),
    HTMLLabelElement: Interface::with("HTMLLabelElement", under(Class::HTMLElement),
        0, custom::construct, html::LABEL),
    HTMLLegendElement: Interface::with("HTMLLegendElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLLIElement: Interface::with("HTMLLIElement", under(Class::HTMLElement),
        0, custom::construct, html::LIST_ITEM),
    HTMLLinkElement: Interface::with("HTMLLinkElement", under(Class::HTMLElement),
        0, custom::construct, html::LINK),
    HTMLMapElement: Interface::with("HTMLMapElement", under(Class::HTMLElement),
        0, custom::construct, html::MAP),
    HTMLMetaElement: Interface::with("HTMLMetaElement", under(Class::HTMLElement),
        0, custom::construct, html::META),
    HTMLMeterElement: Interface::with("HTMLMeterElement", under(Class::HTMLElement),
        0, custom::construct, html::PROGRESS),
    HTMLModElement: Interface::with("HTMLModElement", under(Class::HTMLElement),
        0, custom::construct, html::QUOTE),
    HTMLObjectElement: Interface::with("HTMLObjectElement", under(Class::HTMLElement),
        0, custom::construct, html::OBJECT),
    HTMLOListElement: Interface::with("HTMLOListElement", under(Class::HTMLElement),
        0, custom::construct, html::LIST),
    HTMLOptGroupElement: Interface::with("HTMLOptGroupElement", under(Class::HTMLElement),
        0, custom::construct, html::OPTGROUP),
    HTMLOptionElement: Interface::with("HTMLOptionElement", under(Class::HTMLElement),
        0, custom::construct, html::OPTION),
    HTMLOutputElement: Interface::with("HTMLOutputElement", under(Class::HTMLElement),
        0, custom::construct, html::OUTPUT),
    HTMLParagraphElement: Interface::with("HTMLParagraphElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLParamElement: Interface::with("HTMLParamElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLPictureElement: Interface::with("HTMLPictureElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLPreElement: Interface::with("HTMLPreElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLProgressElement: Interface::with("HTMLProgressElement", under(Class::HTMLElement),
        0, custom::construct, html::PROGRESS),
    HTMLQuoteElement: Interface::with("HTMLQuoteElement", under(Class::HTMLElement),
        0, custom::construct, html::QUOTE),
    HTMLScriptElement: Interface::with("HTMLScriptElement", under(Class::HTMLElement),
        0, custom::construct, html::SCRIPT),
    HTMLSelectElement: Interface::with("HTMLSelectElement", under(Class::HTMLElement),
        0, custom::construct, html::SELECT),
    HTMLSlotElement: Interface::with("HTMLSlotElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLSourceElement: Interface::with("HTMLSourceElement", under(Class::HTMLElement),
        0, custom::construct, html::SOURCE),
    HTMLSpanElement: Interface::with("HTMLSpanElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLStyleElement: Interface::with("HTMLStyleElement", under(Class::HTMLElement),
        0, custom::construct, html::STYLE),
    HTMLTableElement: Interface::with("HTMLTableElement", under(Class::HTMLElement),
        0, custom::construct, html::TABLE),
    HTMLTableCaptionElement: Interface::with("HTMLTableCaptionElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLTableCellElement: Interface::with("HTMLTableCellElement", under(Class::HTMLElement),
        0, custom::construct, html::CELL),
    HTMLTableColElement: Interface::with("HTMLTableColElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLTableRowElement: Interface::with("HTMLTableRowElement", under(Class::HTMLElement),
        0, custom::construct, html::ROW),
    HTMLTableSectionElement: Interface::with("HTMLTableSectionElement", under(Class::HTMLElement),
        0, custom::construct, html::SECTION),
    HTMLTemplateElement: Interface::with("HTMLTemplateElement", under(Class::HTMLElement),
        0, custom::construct, html::TEMPLATE),
    HTMLTextAreaElement: Interface::with("HTMLTextAreaElement", under(Class::HTMLElement),
        0, custom::construct, html::AREA),
    HTMLTimeElement: Interface::with("HTMLTimeElement", under(Class::HTMLElement),
        0, custom::construct, html::TIME),
    HTMLTitleElement: Interface::with("HTMLTitleElement", under(Class::HTMLElement),
        0, custom::construct, html::TITLE),
    HTMLTrackElement: Interface::with("HTMLTrackElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLUListElement: Interface::with("HTMLUListElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    HTMLVideoElement: Interface::with("HTMLVideoElement", under(Class::HTMLMediaElement),
        0, custom::construct, html::VIDEO),
    HTMLUnknownElement: Interface::with("HTMLUnknownElement", under(Class::HTMLElement),
        0, custom::construct, NONE),
    SVGElement: Interface::new("SVGElement", under(Class::Element), html::SVG),
    SVGGraphicsElement: Interface::new("SVGGraphicsElement", under(Class::SVGElement), NONE),
    SVGSVGElement: Interface::new("SVGSVGElement", under(Class::SVGGraphicsElement), NONE),
    MathMLElement: Interface::new("MathMLElement", under(Class::Element), html::SVG),
    Event: with_statics(Interface::with("Event", None, 1, events::construct, events::EVENT),
        events::PHASES),
    UIEvent: Interface::with("UIEvent", under(Class::Event), 1, events::construct, events::UI),
    MouseEvent: Interface::with("MouseEvent", under(Class::UIEvent),
        1, events::construct, events::MOUSE),
    KeyboardEvent: Interface::with("KeyboardEvent", under(Class::UIEvent),
        1, events::construct, events::KEYBOARD),
    CustomEvent: Interface::with("CustomEvent", under(Class::Event),
        1, events::construct, events::CUSTOM),
    MessageEvent: Interface::with("MessageEvent", under(Class::Event),
        1, events::construct, events::MESSAGE),
    PointerEvent: Interface::with("PointerEvent", under(Class::MouseEvent), 1, events::construct, &[
        getter("pointerId", events::field), getter("width", events::field),
        getter("height", events::field), getter("pressure", events::field),
        getter("tiltX", events::field), getter("tiltY", events::field),
        getter("pointerType", events::field), getter("isPrimary", events::field)
    ]),
    DragEvent: Interface::with("DragEvent", under(Class::MouseEvent), 1, events::construct, &[
        getter("dataTransfer", events::field)
    ]),
    WheelEvent: Interface::with("WheelEvent", under(Class::MouseEvent), 1, events::construct, &[
        getter("deltaX", events::field), getter("deltaY", events::field),
        getter("deltaZ", events::field), getter("deltaMode", events::field)
    ]),
    InputEvent: Interface::with("InputEvent", under(Class::UIEvent), 1, events::construct, &[
        getter("data", events::field), getter("inputType", events::field),
        getter("isComposing", events::field)
    ]),
    FocusEvent: Interface::with("FocusEvent", under(Class::UIEvent), 1, events::construct, &[
        getter("relatedTarget", events::field)
    ]),
    CompositionEvent: Interface::with("CompositionEvent", under(Class::UIEvent),
        1, events::construct, &[
        getter("data", events::field)
    ]),
    ErrorEvent: Interface::with("ErrorEvent", under(Class::Event), 1, events::construct, &[
        getter("message", events::field), getter("filename", events::field),
        getter("lineno", events::field), getter("colno", events::field),
        getter("error", events::field)
    ]),
    PromiseRejectionEvent: Interface::with("PromiseRejectionEvent", under(Class::Event),
        1, events::construct, &[
        getter("promise", events::field), getter("reason", events::field)
    ]),
    SubmitEvent: Interface::with("SubmitEvent", under(Class::Event), 1, events::construct, &[
        getter("submitter", events::field)
    ]),
    FormDataEvent: Interface::with("FormDataEvent", under(Class::Event), 1, events::construct, &[
        getter("formData", events::field)
    ]),
    ProgressEvent: Interface::with("ProgressEvent", under(Class::Event), 1, events::construct, &[
        getter("lengthComputable", events::field), getter("loaded", events::field),
        getter("total", events::field)
    ]),
    HashChangeEvent: Interface::with("HashChangeEvent", under(Class::Event),
        1, events::construct, &[
        getter("oldURL", events::field), getter("newURL", events::field)
    ]),
    PopStateEvent: Interface::with("PopStateEvent", under(Class::Event), 1, events::construct, &[
        getter("state", events::field)
    ]),
    StorageEvent: Interface::with("StorageEvent", under(Class::Event), 1, events::construct, &[
        getter("key", events::field), getter("oldValue", events::field),
        getter("newValue", events::field), getter("url", events::field),
        getter("storageArea", events::field)
    ]),
    PageTransitionEvent: Interface::with("PageTransitionEvent", under(Class::Event),
        1, events::construct, &[
        getter("persisted", events::field)
    ]),
    ToggleEvent: Interface::with("ToggleEvent", under(Class::Event), 1, events::construct, &[
        getter("oldState", events::field), getter("newState", events::field)
    ]),
    TransitionEvent: Interface::with("TransitionEvent", under(Class::Event),
        1, events::construct, &[
        getter("propertyName", events::field), getter("elapsedTime", events::field),
        getter("pseudoElement", events::field)
    ]),
    AnimationEvent: Interface::with("AnimationEvent", under(Class::Event), 1, events::construct, &[
        getter("animationName", events::field), getter("elapsedTime", events::field),
        getter("pseudoElement", events::field)
    ]),
    ClipboardEvent: Interface::with("ClipboardEvent", under(Class::Event), 1, events::construct, &[
        getter("clipboardData", events::field)
    ]),
    MediaQueryListEvent: Interface::with("MediaQueryListEvent", under(Class::Event),
        1, events::construct, &[
        getter("matches", events::field), getter("media", events::field)
    ]),
    NodeList: Interface::new("NodeList", None, lists::NODES),
    HTMLCollection: Interface::new("HTMLCollection", None, lists::COLLECTION),
    HTMLOptionsCollection: Interface::new("HTMLOptionsCollection", under(Class::HTMLCollection),
        lists::OPTIONS),
    HTMLFormControlsCollection: Interface::new("HTMLFormControlsCollection", under(Class::HTMLCollection), NONE),
    DOMTokenList: Interface::new("DOMTokenList", None, lists::TOKENS),
    NamedNodeMap: Interface::new("NamedNodeMap", None, element::NAMED_NODES),
    DOMStringMap: Interface::new("DOMStringMap", None, NONE),
    CSSStyleDeclaration: Interface::new("CSSStyleDeclaration", None, style::DECLARATION),
    ValidityState: Interface::new("ValidityState", None, html::VALIDITY),
    MutationObserver: Interface::with("MutationObserver", None, 1, observe::construct, observe::OBSERVER),
    MutationRecord: Interface::new("MutationRecord", None, NONE),
    DOMRectReadOnly: Interface::new("DOMRectReadOnly", None, NONE),
    DOMRect: Interface::with("DOMRect", under(Class::DOMRectReadOnly), 0, element::new_rect, NONE),
    DOMImplementation: Interface::new("DOMImplementation", None, document::IMPLEMENTATION),
    Location: Interface::new("Location", None, window::LOCATION),
    History: Interface::new("History", None, history::HISTORY),
    Storage: Interface::new("Storage", None, storage::MEMBERS),
    Navigator: Interface::new("Navigator", None, window::NAVIGATOR),
    Screen: Interface::new("Screen", None, window::SCREEN),
    Console: Interface::new("Console", None, window::CONSOLE),
    Crypto: Interface::new("Crypto", None, window::CRYPTO),
    CustomElementRegistry: Interface::new("CustomElementRegistry", None, window::REGISTRY),
    Image: Interface::with("Image", under(Class::HTMLElement), 0, html::MAKE, NONE),
    Option: Interface::with("Option", under(Class::HTMLElement), 0, html::MAKE, NONE),
    Audio: Interface::with("Audio", under(Class::HTMLElement), 0, html::MAKE, NONE),
}

pub(crate) fn by_name(name: &str) -> Option<Class> {
    let at = INTERFACES.iter().position(|class| class.name == name)?;
    ALL.get(at).copied()
}

/// The class of an element.
#[rustfmt::skip]
pub(crate) fn class_of(element: &Element) -> Class {
    match element.namespace {
        Namespace::Svg if &*element.name == "svg" => return Class::SVGSVGElement,
        Namespace::Svg => return Class::SVGGraphicsElement,
        Namespace::MathMl => return Class::MathMLElement,
        Namespace::Html => {}
    }
    match &*element.name {
        "a" => Class::HTMLAnchorElement,
        "area" => Class::HTMLAreaElement,
        "audio" => Class::HTMLAudioElement,
        "base" => Class::HTMLBaseElement,
        "body" => Class::HTMLBodyElement,
        "br" => Class::HTMLBRElement,
        "button" => Class::HTMLButtonElement,
        "canvas" => Class::HTMLCanvasElement,
        "datalist" => Class::HTMLDataListElement,
        "data" => Class::HTMLDataElement,
        "details" => Class::HTMLDetailsElement,
        "dialog" => Class::HTMLDialogElement,
        "div" => Class::HTMLDivElement,
        "dl" => Class::HTMLDListElement,
        "embed" => Class::HTMLEmbedElement,
        "fieldset" => Class::HTMLFieldSetElement,
        "font" => Class::HTMLFontElement,
        "form" => Class::HTMLFormElement,
        "frameset" => Class::HTMLFrameSetElement,
        "head" => Class::HTMLHeadElement,
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => Class::HTMLHeadingElement,
        "hr" => Class::HTMLHRElement,
        "html" => Class::HTMLHtmlElement,
        "iframe" | "frame" => Class::HTMLIFrameElement,
        "img" => Class::HTMLImageElement,
        "input" => Class::HTMLInputElement,
        "label" => Class::HTMLLabelElement,
        "legend" => Class::HTMLLegendElement,
        "li" => Class::HTMLLIElement,
        "link" => Class::HTMLLinkElement,
        "map" => Class::HTMLMapElement,
        "meta" => Class::HTMLMetaElement,
        "meter" => Class::HTMLMeterElement,
        "ins" | "del" => Class::HTMLModElement,
        "object" => Class::HTMLObjectElement,
        "ol" => Class::HTMLOListElement,
        "optgroup" => Class::HTMLOptGroupElement,
        "option" => Class::HTMLOptionElement,
        "output" => Class::HTMLOutputElement,
        "p" => Class::HTMLParagraphElement,
        "param" => Class::HTMLParamElement,
        "picture" => Class::HTMLPictureElement,
        "pre" | "listing" | "xmp" => Class::HTMLPreElement,
        "progress" => Class::HTMLProgressElement,
        "blockquote" | "q" => Class::HTMLQuoteElement,
        "script" => Class::HTMLScriptElement,
        "select" => Class::HTMLSelectElement,
        "slot" => Class::HTMLSlotElement,
        "source" => Class::HTMLSourceElement,
        "span" => Class::HTMLSpanElement,
        "style" => Class::HTMLStyleElement,
        "table" => Class::HTMLTableElement,
        "caption" => Class::HTMLTableCaptionElement,
        "td" | "th" => Class::HTMLTableCellElement,
        "col" | "colgroup" => Class::HTMLTableColElement,
        "tr" => Class::HTMLTableRowElement,
        "tbody" | "thead" | "tfoot" => Class::HTMLTableSectionElement,
        "template" => Class::HTMLTemplateElement,
        "textarea" => Class::HTMLTextAreaElement,
        "time" => Class::HTMLTimeElement,
        "title" => Class::HTMLTitleElement,
        "track" => Class::HTMLTrackElement,
        "ul" => Class::HTMLUListElement,
        "video" => Class::HTMLVideoElement,
        "abbr" | "acronym" | "address" | "article" | "aside" | "b" | "bdi" | "bdo" | "big"
        | "center" | "cite" | "code" | "dd" | "dfn" | "dt" | "em" | "figcaption" | "figure"
        | "footer" | "header" | "hgroup" | "i" | "kbd" | "main" | "mark" | "menu" | "nav"
        | "nobr" | "noembed" | "noframes" | "noscript" | "plaintext" | "rp" | "rt" | "ruby"
        | "s" | "samp" | "search" | "section" | "small" | "strike" | "strong" | "sub"
        | "summary" | "sup" | "tt" | "u" | "var" | "wbr" => Class::HTMLElement,
        // The names of custom elements have this sign.
        name if name.contains('-') => Class::HTMLElement,
        _ => Class::HTMLUnknownElement,
    }
}
