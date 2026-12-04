// SPDX-License-Identifier: GPL-3.0-only
//! The choice of the language, saved in the user's configuration.
//! (A test binary of its own: it changes XDG_CONFIG_HOME.)

use zfs_toolbox_common::actions::{self, ActionId, FieldKind, Subject};
use zfs_toolbox_common::i18n::{chosen_language, set_language, AUTOMATIC};

#[test]
fn saves_and_reads_the_chosen_language() {
    let dir = std::env::temp_dir().join(format!("zt-language-{}", std::process::id()));
    std::env::set_var("XDG_CONFIG_HOME", &dir);

    assert_eq!(chosen_language(), None);
    let Subject::Language { chosen } = actions::language_subject() else {
        panic!("not the language subject");
    };
    assert_eq!(chosen, AUTOMATIC);

    for code in ["fr", "en", "de", "es"] {
        set_language(code).unwrap();
        assert_eq!(chosen_language(), Some(code));
    }
    set_language(AUTOMATIC).unwrap();
    assert_eq!(chosen_language(), None);
    assert!(set_language("xx").is_err());

    // The action offers Automatic and the four languages, the saved one
    // first selected.
    set_language("de").unwrap();
    let subject = actions::language_subject();
    let caps = zfs_core::access::Capabilities::read_only(&zfs_core::server::Server::local());
    let list = actions::actions(&subject, &caps);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, ActionId::Language);
    assert!(list[0].is_available());
    let FieldKind::Choice(options) = &list[0].fields[0].kind else {
        panic!("not a choice");
    };
    let codes: Vec<&str> = options.iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(codes, [AUTOMATIC, "fr", "en", "de", "es"]);
    assert_eq!(list[0].fields[0].default, "de");

    let _ = std::fs::remove_dir_all(&dir);
}
