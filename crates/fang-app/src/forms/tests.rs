use crate::content::{Content, tests::content};
use fang_css::Viewport;
use fang_dom::NodeId;
use fang_sandbox::forms::{Input, Key, Private, Status, Wants};
use fang_sandbox::message::{FromPage, Look};
use fang_text::Fonts;

const LOOK: Look = Look {
    width: 500.0,
    height: 300.0,
    scroll: 0.0,
    scale: 1.0,
    pointer: None,
};
/// Every control is a row of 30 pixels.
const ROWS: &str = "<style>body, form { margin: 0 } input, button, select, textarea, details, \
    summary { display: block; margin: 0; width: 300px; height: 30px; box-sizing: border-box; \
    padding: 0; border: 0 } details { height: auto }</style>";

struct Sheet {
    content: Content,
    fonts: Fonts,
    out: Vec<FromPage>,
}

impl Sheet {
    fn new(html: &str) -> Self {
        Self {
            content: content("text/html", format!("{ROWS}{html}").as_bytes()),
            fonts: Fonts::new(),
            out: Vec::new(),
        }
    }

    fn layout(&mut self) -> fang_layout::Page {
        let view = Viewport {
            width: LOOK.width,
            height: LOOK.height,
        };
        let mut page = self.content.layout(&self.fonts, view);
        self.content.place(&mut page, LOOK);
        page
    }

    fn input(&mut self, input: Input) {
        let layout = self.layout();
        let used = self.content.input(&layout, &self.fonts, LOOK, input);
        self.out.extend(used.unwrap().out);
    }

    fn click(&mut self, row: u8) {
        self.click_at(20.0, 15.0 + 30.0 * f32::from(row), 1);
    }

    fn click_at(&mut self, x: f32, y: f32, clicks: u8) {
        let shift = false;
        self.input(Input::Press {
            x,
            y,
            clicks,
            shift,
        });
        let control = false;
        self.input(Input::Release { x, y, control });
    }

    fn key(&mut self, key: Key) {
        let (shift, control) = (false, false);
        self.input(Input::Key {
            key,
            shift,
            control,
        });
    }

    fn text(&mut self, text: &str) {
        self.input(Input::Text(Private(text.into())));
    }

    fn status(&mut self, pointer: Option<(f32, f32)>) -> Status {
        let layout = self.layout();
        let look = Look { pointer, ..LOOK };
        self.content.status(&layout, &self.fonts, look).unwrap().1
    }

    fn node(&self, id: &str) -> NodeId {
        let doc = &self.content.doc;
        let is_it = |node: &NodeId| {
            let element = doc.element(*node);
            element.is_some_and(|element| element.attr("id") == Some(id))
        };
        doc.ids().find(is_it).unwrap()
    }

    fn value(&self, id: &str) -> String {
        let (doc, node) = (&self.content.doc, self.node(id));
        let controls = &self.content.forms.controls;
        match controls.chosen(doc, node).first() {
            Some(option) => fang_forms::option_text(doc, *option),
            None => controls.value(doc, node).into_owned(),
        }
    }

    fn is_checked(&self, id: &str) -> bool {
        let (doc, node) = (&self.content.doc, self.node(id));
        self.content.forms.controls.is_checked(doc, node)
    }
}

#[test]
fn the_focus_goes_round() {
    let mut sheet = Sheet::new(
        "<input id=a><input id=b disabled><input id=c tabindex=-1><input type=hidden>\
         <button id=d>x</button>",
    );
    for expected in ["a", "d", "a"] {
        sheet.key(Key::Tab);
        assert_eq!(sheet.content.forms.focus, Some(sheet.node(expected)));
    }
    assert_eq!(sheet.status(None).wants, Wants::Text);
    // A click beside everything takes it away.
    sheet.click(8);
    assert_eq!(sheet.status(None).wants, Wants::Nothing);
}

#[test]
fn some_fields_cannot_be_changed() {
    let mut sheet = Sheet::new(
        "<input id=a readonly value=old><input id=b disabled value=old><input id=c maxlength=3>\
         <input id=d type=checkbox disabled>",
    );
    for row in 0..4 {
        sheet.click(row);
        sheet.text("12345");
        sheet.key(Key::Backspace);
    }
    assert_eq!((&*sheet.value("a"), &*sheet.value("b")), ("old", "old"));
    assert_eq!(sheet.value("c"), "12");
    assert!(!sheet.is_checked("d"));
}

#[test]
fn passwords_are_not_copied() {
    let mut sheet = Sheet::new("<input id=a type=password><input id=b>");
    for row in 0..2 {
        sheet.click(row);
        sheet.text("secret");
        sheet.key(Key::SelectAll);
        sheet.key(Key::Cut);
    }
    let copied = |message: &FromPage| matches!(message, FromPage::Copy(_));
    assert_eq!(sheet.out.iter().filter(|out| copied(out)).count(), 1);
    assert_eq!((&*sheet.value("a"), &*sheet.value("b")), ("secret", ""));
}

#[test]
fn arrows_choose_in_groups_and_lists() {
    let mut sheet = Sheet::new(
        "<form><input type=radio name=r id=a><input type=radio name=r id=b disabled>\
         <input type=radio name=r id=c><select id=s><option>Ankara<option>Bursa\
         <option disabled>Burdur<option>Bolu</select></form>",
    );
    sheet.click(0);
    sheet.key(Key::Down);
    assert!(sheet.is_checked("c") && !sheet.is_checked("a"));
    sheet.key(Key::Down);
    assert!(sheet.is_checked("a") && !sheet.is_checked("c"));
    sheet.key(Key::Tab);
    assert_eq!(sheet.status(None).wants, Wants::Arrows);
    sheet.key(Key::Down);
    assert_eq!(sheet.value("s"), "Bursa");
    sheet.text("bo");
    assert_eq!(sheet.value("s"), "Bolu");
    // Escape leaves an open list as it was.
    sheet.key(Key::Space);
    assert!(sheet.status(None).open);
    sheet.key(Key::Up);
    sheet.key(Key::Escape);
    assert!(!sheet.status(None).open);
    assert_eq!(sheet.value("s"), "Bolu");
}

#[test]
fn text_areas_have_lines_and_scroll() {
    let mut sheet = Sheet::new("<textarea id=a style='height: 60px'></textarea>");
    sheet.click(0);
    for line in 0..9 {
        sheet.text(&line.to_string());
        sheet.key(Key::Enter);
    }
    let status = sheet.status(Some((20.0, 20.0)));
    assert!(status.text && status.up && !status.down);
    sheet.key(Key::Up);
    sheet.key(Key::Up);
    sheet.text("x");
    assert_eq!(sheet.value("a"), "0\n1\n2\n3\n4\n5\n6\nx7\n8\n");
    let (x, y) = (20.0, 20.0);
    sheet.input(Input::Wheel { x, y, by: -9000.0 });
    let status = sheet.status(Some((20.0, 20.0)));
    assert!(!status.up && status.down);
    // Two clicks take a word, and three the line.
    sheet.click_at(3.0, 8.0, 3);
    sheet.text("new");
    assert!(sheet.value("a").starts_with("new"));
}

#[test]
fn boxes_of_the_page_scroll() {
    let mut sheet = Sheet::new(
        "<div style='height:60px; overflow:auto'><input id=a><input id=b><input id=c><input id=d>\
         </div>",
    );
    let at = |sheet: &mut Sheet| {
        let status = sheet.status(Some((20.0, 15.0)));
        (status.up, status.down)
    };
    assert_eq!(at(&mut sheet), (false, true));
    let (x, y) = (20.0, 15.0);
    sheet.input(Input::Wheel { x, y, by: 30.0 });
    assert_eq!(at(&mut sheet), (true, true));
    sheet.click(0);
    assert_eq!(sheet.content.forms.focus, Some(sheet.node("b")));
    // The focus is always scrolled into view.
    sheet.key(Key::Tab);
    sheet.key(Key::Tab);
    assert_eq!(at(&mut sheet), (true, false));
    assert!(sheet.out.is_empty());
    // The bar at the right is pulled up again.
    let (x, clicks, shift) = (LOOK.width - 3.0, 1, false);
    sheet.input(Input::Press {
        x,
        y: 45.0,
        clicks,
        shift,
    });
    sheet.input(Input::Drag { x: 0.0, y: -50.0 });
    assert_eq!(at(&mut sheet), (false, true));
    sheet.input(Input::Release {
        x: 0.0,
        y: 15.0,
        control: false,
    });
    assert_eq!(sheet.content.forms.focus, Some(sheet.node("d")));
}

#[test]
fn opens_details_and_resets_forms() {
    let mut sheet = Sheet::new(
        "<form><input id=a value=old><button type=reset>x</button></form>\
         <details id=d><summary>more</summary><input id=b></details>",
    );
    sheet.click(0);
    sheet.text("new");
    assert_eq!(sheet.value("a").len(), 6);
    sheet.click(1);
    assert_eq!(sheet.value("a"), "old");
    let hidden = sheet.layout().links.len();
    sheet.click(2);
    assert!(sheet.layout().links.len() > hidden);
    sheet.click(3);
    assert_eq!(sheet.content.forms.focus, Some(sheet.node("b")));
}

#[test]
fn files_go_only_to_the_field_that_asked() {
    let file = |number| fang_forms::File {
        number,
        name: format!("{number}.txt"),
        size: 5,
    };
    let mut sheet = Sheet::new("<input type=file id=a><input type=file id=b multiple>");
    sheet.input(Input::Files(vec![file(1)]));
    sheet.click(0);
    assert!(matches!(sheet.out.last(), Some(FromPage::Pick(pick)) if !pick.multiple));
    sheet.input(Input::Files(vec![file(1), file(2)]));
    sheet.input(Input::Files(vec![file(3)]));
    let controls = &sheet.content.forms.controls;
    assert_eq!(controls.files(sheet.node("a")), [file(1)]);
    assert!(controls.files(sheet.node("b")).is_empty());
}
