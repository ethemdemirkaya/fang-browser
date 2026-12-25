//! The clipboard of Windows. Another program can hold it; then nothing happens.

use super::App;

// Tests leave the clipboard of the person alone and use this one. The second part tells whether
// the text would stay out of the history of Windows.
#[cfg(test)]
thread_local! {
    pub static COPIED: std::cell::RefCell<(String, bool)> = const {
        std::cell::RefCell::new((String::new(), false))
    };
}

/// `hidden`: Windows keeps it neither in its clipboard history nor in the cloud.
#[cfg(not(test))]
fn put(text: &str, hidden: bool) -> Result<(), arboard::Error> {
    use arboard::SetExtWindows;
    let mut clipboard = arboard::Clipboard::new()?;
    if !hidden {
        return clipboard.set_text(text);
    }
    let set = clipboard.set().exclude_from_monitoring();
    set.exclude_from_cloud().exclude_from_history().text(text)
}

#[cfg(test)]
fn put(text: &str, hidden: bool) -> Result<(), arboard::Error> {
    COPIED.set((text.to_owned(), hidden));
    Ok(())
}

impl App {
    /// Everything that is copied goes through here. Returns whether it worked.
    pub fn copy_text(&self, text: &str) -> bool {
        put(text, self.private).is_ok()
    }

    /// Copies a password. It stays out of the history of Windows in every window.
    pub fn copy_secret(&self, text: &str) -> bool {
        put(text, true).is_ok()
    }

    #[cfg(not(test))]
    pub fn paste_text(&self) -> Option<String> {
        arboard::Clipboard::new().ok()?.get_text().ok()
    }

    #[cfg(test)]
    pub fn paste_text(&self) -> Option<String> {
        Some(COPIED.with_borrow(|(text, _)| text.clone()))
    }
}
