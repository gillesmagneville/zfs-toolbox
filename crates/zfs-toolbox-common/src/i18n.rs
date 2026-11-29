// SPDX-License-Identifier: GPL-3.0-only
//! Translations.
//!
//! Source strings are written in English. At start-up gettext picks the
//! catalogue matching the system language (`LANGUAGE`, `LC_ALL`,
//! `LC_MESSAGES`, `LANG`). Languages without a catalogue (anything other
//! than French, German and Spanish) automatically fall back to English.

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
/// install), then the build-time default.
pub fn locale_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ZFS_TOOLBOX_LOCALEDIR") {
        return PathBuf::from(dir);
    }
    let relocated = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.parent()?.join("share/locale")))
        .filter(|dir| {
            std::fs::read_dir(dir).is_ok_and(|langs| {
                langs.flatten().any(|lang| {
                    lang.path()
                        .join("LC_MESSAGES")
                        .join(format!("{GETTEXT_PACKAGE}.mo"))
                        .is_file()
                })
            })
        });
    relocated.unwrap_or_else(|| PathBuf::from(LOCALEDIR))
}

/// Sets the locale from the environment and loads the translations.
///
/// Call it first thing in `main`, before any thread is started.
pub fn init() {
    // SAFETY: called at the start of `main`, before any other thread exists
    // and before anything reads the locale.
    unsafe {
        setlocale(LocaleCategory::LcAll, "");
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
        assert_eq!(gettext_f("{} of {}", &["1", "2"]), "1 of 2");
        assert_eq!(gettext_f("no placeholder", &["x"]), "no placeholder");
        // An argument containing "{}" is not substituted again.
        assert_eq!(fill("{} and {}".into(), &["{}", "b"]), "{} and b");
    }
}
