use super::*;
use std::cell::Cell;
use std::collections::HashMap;
type Dictionary = HashMap<String, String>;
thread_local! {
    static SELECTED:Cell<i32>=const{Cell::new(0)};
    static OVERLAY:RefCell<Option<slint::Weak<Overlay>>>=const{RefCell::new(None)};
    static CATALOG:RefCell<(i32,Dictionary)>=RefCell::new((-1,Dictionary::new()));
}
macro_rules! languages {
    ($($code:literal),+)=>{const CATALOGS:&[(&str,&str)]=&[$(($code,include_str!(concat!("../../src/i18n/",$code,".json")))),+];}
}
languages!(
    "zh-Hans", "en", "zh-Hant", "de", "es", "fr", "id", "it", "ja", "ko", "nl", "pl", "pt-BR",
    "ru", "th", "tr", "uk", "vi"
);
pub fn code(idx: i32) -> &'static str {
    CATALOGS.get(idx as usize).unwrap_or(&CATALOGS[0]).0
}
pub fn current() -> i32 {
    SELECTED.with(Cell::get)
}
pub fn init(locale: Locale<'_>) {
    locale.on_lookup(lookup);
    locale.set_language(current());
}
fn lookup(idx: i32, en: slint::SharedString) -> slint::SharedString {
    CATALOG.with_borrow_mut(|(loaded, map)| {
        if *loaded != idx {
            *map = CATALOGS
                .get(idx as usize)
                .and_then(|(_, raw)| serde_json::from_str(raw).ok())
                .unwrap_or_default();
            *loaded = idx;
        }
        map.get(en.as_str())
            .map(|s| slint::SharedString::from(s.as_str()))
            .unwrap_or(en)
    })
}
pub fn translate(zh: &str, en: &str) -> slint::SharedString {
    match current() {
        0 => zh.into(),
        1 => en.into(),
        idx => lookup(idx, en.into()),
    }
}
pub fn load(ui: &Overlay, language: &str) {
    OVERLAY.replace(Some(ui.as_weak()));
    set(CATALOGS
        .iter()
        .position(|(code, _)| *code == language)
        .unwrap_or(0) as i32);
}
pub fn set(idx: i32) {
    SELECTED.with(|s| s.set(idx));
    #[cfg(target_os = "macos")]
    macos::localize_menu();
    OVERLAY.with_borrow(|slot| {
        if let Some(ui) = slot.as_ref().and_then(|ui| ui.upgrade()) {
            ui.global::<Locale>().set_language(idx);
        }
    });
    if let Some(ui) = library::current() {
        ui.global::<Locale>().set_language(idx);
    }
}
#[test]
fn packaged_languages_have_core_actions() {
    for (name, raw) in CATALOGS {
        let data: Dictionary = serde_json::from_str(raw).unwrap();
        for key in ["Copy", "Cancel", "Settings", "Library"] {
            assert!(
                data.get(key).is_some_and(|s| !s.is_empty()),
                "{name}: {key}"
            );
        }
    }
}
