// SPDX-License-Identifier: GPL-3.0-only
//! Translations.
//!
//! Source strings are written in English. At start-up gettext picks the
//! catalogue matching the system language (`LANGUAGE`, `LC_ALL`,
//! `LC_MESSAGES`, `LANG`). Languages without a catalogue (anything other
//! than French, German and Spanish) automatically fall back to English.
//!
//! The user may choose another language (“Language…” in the main menu of
//! the window, `L` in the terminal interface): it is kept in
//! `~/.config/zfs-toolbox/language.toml` and applied at start-up, before
//! the system language.

use std::path::PathBuf;

use gettextrs::{
    bind_textdomain_codeset, bindtextdomain, gettext, setlocale, textdomain, LocaleCategory,
};

use crate::GETTEXT_PACKAGE;

/// Default directory of compiled translations, overridable at build time.
const LOCALEDIR: &str = match option_env!("ZFS_TOOLBOX_LOCALEDIR") {
    Some(dir) => dir,
    None => "/usr/share/locale",
};

/// Directory holding `<lang>/LC_MESSAGES/zfs-toolbox.mo`.
///
/// In order: `ZFS_TOOLBOX_LOCALEDIR`, then `../share/locale` next to the
/// executable when it holds our translations (AppImage or relocated
/// install), then `../data/locale` likewise (a build run from target/,
/// whose catalogues the build compiles: those installed by an older
/// package lack the newer strings), then the build-time default.
pub fn locale_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ZFS_TOOLBOX_LOCALEDIR") {
        return PathBuf::from(dir);
    }
    let holds_ours = |dir: &PathBuf| {
        std::fs::read_dir(dir).is_ok_and(|langs| {
            langs.flatten().any(|lang| {
                lang.path()
                    .join("LC_MESSAGES")
                    .join(format!("{GETTEXT_PACKAGE}.mo"))
                    .is_file()
            })
        })
    };
    let prefix = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.parent()?.to_path_buf()));
    ["share/locale", "data/locale"]
        .iter()
        .filter_map(|sub| prefix.as_ref().map(|p| p.join(sub)))
        .find(holds_ours)
        .unwrap_or_else(|| PathBuf::from(LOCALEDIR))
}

/// The languages of the interface: code and name in that language.
pub const LANGUAGES: [(&str, &str); 4] = [
    ("fr", "Français"),
    ("en", "English"),
    ("de", "Deutsch"),
    ("es", "Español"),
];

/// The value of the language choice that follows the system.
pub const AUTOMATIC: &str = "auto";

/// The user's choice of language, in `language.toml`.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct LanguageConfig {
    /// One of [`LANGUAGES`]; absent: the language of the system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    language: Option<String>,
}

fn language_path() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|d| d.join("zfs-toolbox/language.toml"))
}

/// The language chosen by the user, if any (and known).
pub fn chosen_language() -> Option<&'static str> {
    let text = std::fs::read_to_string(language_path()?).ok()?;
    let config: LanguageConfig = toml::from_str(&text).ok()?;
    let code = config.language?;
    LANGUAGES.iter().map(|(c, _)| *c).find(|c| *c == code)
}

/// The language in use now: the chosen one, else the first of the system
/// that has a catalogue, else English.
pub fn current_language() -> &'static str {
    if let Some(code) = chosen_language() {
        return code;
    }
    let system = ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_default();
    system
        .split(':')
        .filter_map(|l| l.get(..2))
        .find_map(|l| LANGUAGES.iter().map(|(c, _)| *c).find(|c| *c == l))
        .unwrap_or("en")
}

/// Saves the choice of language ([`AUTOMATIC`] or a code of
/// [`LANGUAGES`]). It applies at the next start.
pub fn set_language(code: &str) -> Result<(), String> {
    let language = match code {
        AUTOMATIC => None,
        code if LANGUAGES.iter().any(|(c, _)| *c == code) => Some(code.to_owned()),
        other => return Err(gettext_f("Unknown language: {}", &[other])),
    };
    let path = language_path().ok_or_else(|| gettext("HOME is not set."))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let body = toml::to_string(&LanguageConfig { language }).unwrap_or_default();
    let text = format!(
        "# Language of ZFS Toolbox for this user: fr, en, de or es; absent: the system's.\n{body}"
    );
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Whether gettext ignores `LANGUAGE` with these messages' locale.
fn is_c_locale() -> bool {
    // SAFETY: a null locale only queries; the result is copied at once.
    unsafe {
        let current = libc::setlocale(libc::LC_MESSAGES, std::ptr::null());
        if current.is_null() {
            return true;
        }
        matches!(
            std::ffi::CStr::from_ptr(current).to_bytes(),
            b"C" | b"POSIX"
        )
    }
}

/// Makes gettext use `code`, whatever the system language.
fn apply_language(code: &str) {
    // SAFETY (set_var): called from `init`, before any other thread.
    std::env::set_var("LANGUAGE", code);
    if code == "en" || !is_c_locale() {
        return;
    }
    // In the C locale gettext ignores LANGUAGE: take a locale of that
    // language for the messages only, else C.UTF-8. Through the
    // environment, since GTK sets the locale again from it.
    let country = match code {
        "fr" => "FR",
        "de" => "DE",
        "es" => "ES",
        _ => "",
    };
    let Some(messages) = [
        format!("{code}_{country}.UTF-8"),
        format!("{code}_{country}.utf8"),
        "C.UTF-8".to_owned(),
        "C.utf8".to_owned(),
    ]
    .into_iter()
    .find(|name| {
        let Ok(name) = std::ffi::CString::new(name.as_str()) else {
            return false;
        };
        // SAFETY: called from `init`, before any other thread.
        !unsafe { libc::setlocale(libc::LC_MESSAGES, name.as_ptr()) }.is_null()
    }) else {
        return;
    };
    // LC_ALL would override LC_MESSAGES: it becomes LANG, the default of
    // the other categories, which thus do not change.
    if let Some(all) = std::env::var_os("LC_ALL").filter(|v| !v.is_empty()) {
        std::env::set_var("LANG", all);
        std::env::remove_var("LC_ALL");
    }
    std::env::set_var("LC_MESSAGES", messages);
}

/// Sets the locale from the environment and loads the translations, in
/// the language chosen by the user if any.
///
/// Call it first thing in `main`, before any thread is started.
pub fn init() {
    // SAFETY: called at the start of `main`, before any other thread exists
    // and before anything reads the locale.
    unsafe {
        setlocale(LocaleCategory::LcAll, "");
    }
    if let Some(code) = chosen_language() {
        apply_language(code);
    }
    // Failures only mean that the interface stays in English.
    let _ = bindtextdomain(GETTEXT_PACKAGE, locale_dir());
    let _ = bind_textdomain_codeset(GETTEXT_PACKAGE, "UTF-8");
    let _ = textdomain(GETTEXT_PACKAGE);
}

/// Translates `msgid` and replaces each `{}` with the next argument.
///
/// Translators may not reorder the placeholders; use one placeholder per
/// message when the order could differ between languages.
pub fn gettext_f(msgid: &str, args: &[&str]) -> String {
    fill(gettext(msgid), args)
}

/// Replaces each `{}` of an already translated text with the next argument.
pub fn fill(mut text: String, args: &[&str]) -> String {
    let mut from = 0;
    for arg in args {
        match text[from..].find("{}") {
            Some(pos) => {
                let at = from + pos;
                text.replace_range(at..at + 2, arg);
                from = at + arg.len();
            }
            None => break,
        }
    }
    text
}

/// Decimal separator of the current locale (`,` in French and German).
pub fn decimal_separator() -> char {
    // SAFETY: localeconv returns a pointer to static data, valid until the
    // next call to localeconv or setlocale; the character is copied at once.
    unsafe {
        let conv = libc::localeconv();
        if conv.is_null() || (*conv).decimal_point.is_null() {
            return '.';
        }
        std::ffi::CStr::from_ptr((*conv).decimal_point)
            .to_str()
            .ok()
            .and_then(|s| s.chars().next())
            .unwrap_or('.')
    }
}

#[cfg(test)]
mod tests {
    use super::{fill, gettext_f};

    #[test]
    fn replaces_placeholders_in_order() {
        // Called through a variable: these test strings are not extracted.
        let translate = gettext_f;
        assert_eq!(translate("{} of {}", &["1", "2"]), "1 of 2");
        assert_eq!(translate("no placeholder", &["x"]), "no placeholder");
        // An argument containing "{}" is not substituted again.
        assert_eq!(fill("{} and {}".into(), &["{}", "b"]), "{} and b");
    }
}
