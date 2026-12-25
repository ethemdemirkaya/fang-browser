//! Search engines: choosing the one for all searches, and adding own ones.

use super::view::{Panel, rect};
use super::{App, Focus, Overlay};
use crate::strings::strings;
use fang_store::{Engines, Error, Store, keys};
use fang_ui::{Look, TextField, Type};

const FIELD: f32 = 58.0;

#[derive(Default)]
pub struct EngineDialog {
    name: TextField,
    keyword: TextField,
    address: TextField,
    /// The last try to save it was refused.
    invalid: bool,
}

impl EngineDialog {
    pub fn field(&mut self, focus: Focus) -> &mut TextField {
        match focus {
            Focus::Keyword => &mut self.keyword,
            Focus::Link => &mut self.address,
            _ => &mut self.name,
        }
    }
}

impl App {
    /// Changes something about the engines and reads them again.
    fn change_engines(
        &mut self,
        change: impl FnOnce(&mut Store) -> fang_store::Result<()> + Send + 'static,
    ) {
        self.worker.ask_kept(
            move |store| {
                change(store)?;
                store.search_engines()
            },
            |app, engines| app.engines_changed(engines),
        );
    }

    pub fn engines_changed(&mut self, engines: Engines) {
        self.engines = Engines {
            in_private: self.private,
            ..engines
        };
        self.scroll_by(0.0);
    }

    pub fn choose_engine(&mut self, index: usize) {
        if let Some(engine) = self.engines.list.get(index) {
            self.engines.chosen = index;
            let id = engine.id.to_string();
            self.change_engines(move |store| store.set_setting(&keys::SEARCH_ENGINE, &id));
        }
    }

    /// The same for private windows.
    pub fn choose_private_engine(&mut self, index: usize) {
        if let Some(engine) = self.engines.list.get(index) {
            self.engines.private = index;
            let id = engine.id.to_string();
            self.change_engines(move |store| store.set_setting(&keys::PRIVATE_ENGINE, &id));
        }
    }

    pub fn remove_engine(&mut self, index: usize) {
        if let Some(engine) = self.engines.list.get(index) {
            let id = engine.id.to_string();
            self.change_engines(move |store| store.remove_search_engine(&id));
        }
    }

    pub fn add_engine(&mut self) {
        self.overlay = Overlay::Engine(EngineDialog::default());
        self.focus = Focus::Name;
    }

    /// Saves the engine of the dialog, or shows the dialog again if something is wrong.
    pub fn save_engine(&mut self, dialog: EngineDialog) {
        let keyword = dialog.keyword.text().trim().to_owned();
        let mut address = dialog.address.text().trim().to_owned();
        if !address.contains("://") {
            address.insert_str(0, "https://");
        }
        let name = match dialog.name.text().trim() {
            "" => keyword.clone(),
            name => name.to_owned(),
        };
        self.worker.ask_kept(
            move |store| match store.add_search_engine(&name, &keyword, &address) {
                Ok(_) => Ok(Some(store.search_engines()?)),
                Err(Error::Invalid(_)) => Ok(None),
                Err(error) => Err(error),
            },
            |app, saved| match saved {
                Some(engines) => {
                    app.focus = Focus::Page;
                    app.engines_changed(engines);
                }
                None => {
                    app.overlay = Overlay::Engine(EngineDialog {
                        invalid: true,
                        ..dialog
                    });
                }
            },
        );
    }

    pub fn engine_panel<'a>(&'a self, dialog: &'a EngineDialog, panel: &mut Panel<'a>) {
        let text = strings();
        let inside = self.dialog_box(460.0, 312.0, panel);
        let (x, y, width) = (inside.x, inside.y, inside.width);
        panel.text(rect(x, y, width, 28.0), text.add_engine, Type::Title);
        for (row, (label, field, example, focus)) in [
            (text.name, &dialog.name, "Wikipedia", Focus::Name),
            (text.keyword, &dialog.keyword, "w", Focus::Keyword),
            (
                text.engine_address,
                &dialog.address,
                "https://en.wikipedia.org/w/?search=%s",
                Focus::Link,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let y = y + 36.0 + row as f32 * FIELD;
            panel.dim(rect(x, y, width, 18.0), label);
            let area = rect(x, y + 20.0, width, 32.0);
            panel.field(area, field, example, focus, self.focus);
        }
        if dialog.invalid {
            let area = rect(x, y + 38.0 + 3.0 * FIELD, width, 18.0);
            let look = Look::Text {
                text: text.engine_invalid.into(),
                kind: Type::Small,
                dim: false,
            };
            panel.add(area, look, None);
        }
        self.dialog_buttons(inside, text.add, panel);
    }
}
