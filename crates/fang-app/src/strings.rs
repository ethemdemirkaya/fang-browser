//! Texts of the interface.

use std::sync::OnceLock;

pub struct Strings {
    pub new_tab: &'static str,
    pub placeholder: &'static str,
    pub not_secure: &'static str,
    pub load_failed: &'static str,
    pub unsupported: &'static str,
    pub file_type: &'static str,
    pub reopen_tab: &'static str,
    pub close_tab: &'static str,
    pub reload: &'static str,
    pub zoom_in: &'static str,
    pub zoom_out: &'static str,
    pub zoom_reset: &'static str,
    pub exit: &'static str,
}

const ENGLISH: Strings = Strings {
    new_tab: "New tab",
    placeholder: "Search or enter address",
    not_secure: "Not secure",
    load_failed: "This page could not be opened",
    unsupported: "Fang cannot show this file yet",
    file_type: "File type:",
    reopen_tab: "Reopen closed tab",
    close_tab: "Close tab",
    reload: "Reload",
    zoom_in: "Zoom in",
    zoom_out: "Zoom out",
    zoom_reset: "Reset zoom",
    exit: "Exit",
};

const TURKISH: Strings = Strings {
    new_tab: "Yeni sekme",
    placeholder: "Ara veya adres yaz",
    not_secure: "Güvenli değil",
    load_failed: "Bu sayfa açılamadı",
    unsupported: "Fang bu dosyayı henüz gösteremiyor",
    file_type: "Dosya türü:",
    reopen_tab: "Kapatılan sekmeyi aç",
    close_tab: "Sekmeyi kapat",
    reload: "Yenile",
    zoom_in: "Yakınlaştır",
    zoom_out: "Uzaklaştır",
    zoom_reset: "Yakınlaştırmayı sıfırla",
    exit: "Çıkış",
};

/// Texts in the language of Windows, or English.
pub fn strings() -> &'static Strings {
    static CHOICE: OnceLock<&Strings> = OnceLock::new();
    CHOICE.get_or_init(|| match sys_locale::get_locale() {
        Some(locale) if locale.starts_with("tr") => &TURKISH,
        _ => &ENGLISH,
    })
}
