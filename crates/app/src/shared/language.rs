//! The interface language (Configuration › Appearance): the language the app's
//! own text is drawn in, saved in the app's `settings.json`
//! (`gentle_core::locale::SETTINGS_KEY`).
//!
//! English is the default and the fallback, so a user who never opens the
//! setting sees exactly what they saw before, and a text a language is missing
//! is drawn in English instead of being left blank.

use gentle_core::locale::{self, Catalog};
use gpui_kit::{App, Global};
use std::{path::Path, sync::OnceLock};

/// The language in use. Public within the crate so a change can be observed
/// (`cx.observe_global`) by whoever has to draw its text again.
pub(crate) struct InterfaceLanguage(String);

impl Global for InterfaceLanguage {}

/// Every language's text, read once.
pub(crate) fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(Catalog::builtin)
}

/// Read the saved language.
pub fn init(cx: &mut App) {
    cx.set_global(InterfaceLanguage(read_saved(
        crate::shared::themes::store_path().as_deref(),
    )));
}

/// The language in use: the saved one, or English before it is read.
pub fn code(cx: &App) -> String {
    cx.try_global::<InterfaceLanguage>().map_or_else(
        || locale::DEFAULT.to_string(),
        |language| language.0.clone(),
    )
}

/// The app's text for `key` in the language in use.
pub fn text(cx: &App, key: &'static str) -> String {
    catalog().text(&code(cx), key).to_string()
}

/// The text for a key built at run time (from an id), or `fallback` when no
/// language has it: an item without a translation keeps its plain name.
pub fn text_or(cx: &App, key: &str, fallback: &str) -> String {
    catalog()
        .lookup(&code(cx), key)
        .unwrap_or(fallback)
        .to_string()
}

/// Choose and save the language. Written at once (a click, a small file), so
/// writes can't land out of order.
pub fn set_language(language: &str, cx: &mut App) {
    let language = locale::normalize(language);
    cx.set_global(InterfaceLanguage(language.clone()));
    // Every view reads its text while drawing, and a view keeps what it drew
    // until it is asked to draw again (panes, which are cached, included): a
    // redraw of every window is what puts the chosen language on screen. What
    // is not drawn per frame is re-read by its own observer.
    cx.refresh_windows();
    save(crate::shared::themes::store_path().as_deref(), &language);
}

/// Draw in `language` without saving it: for view tests, which must not
/// write the user's settings.
#[cfg(test)]
pub(crate) fn use_for_test(language: &str, cx: &mut App) {
    cx.set_global(InterfaceLanguage(locale::normalize(language)));
}

/// The language `path`'s settings ask for; English when the file, the key or
/// the value is not one the app knows.
fn read_saved(path: Option<&Path>) -> String {
    path.and_then(|path| crate::shared::themes::read_key(path, locale::SETTINGS_KEY))
        .map(|value| locale::from_json(&value))
        .unwrap_or_else(|| locale::DEFAULT.to_string())
}

fn save(path: Option<&Path>, language: &str) {
    let Some(path) = path else {
        return;
    };
    if let Err(err) =
        crate::shared::themes::write_key(path, locale::SETTINGS_KEY, locale::to_json(language))
    {
        eprintln!("gentle-shell-gpui: could not save the interface language: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_is_saved_and_read_back_while_a_value_the_app_does_not_know_is_english() {
        let dir = std::env::temp_dir().join(format!("language-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");

        assert_eq!(
            read_saved(Some(&path)),
            locale::DEFAULT,
            "nothing saved yet"
        );

        save(Some(&path), "es");
        assert_eq!(read_saved(Some(&path)), "es");
        assert!(
            std::fs::read_to_string(&path).unwrap().contains("\"es\""),
            "the choice survives the next start"
        );

        crate::shared::themes::write_key(
            &path,
            locale::SETTINGS_KEY,
            serde_json::Value::from("fr"),
        )
        .unwrap();
        assert_eq!(
            read_saved(Some(&path)),
            locale::DEFAULT,
            "an unknown language"
        );

        assert_eq!(read_saved(None), locale::DEFAULT, "no data folder");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
