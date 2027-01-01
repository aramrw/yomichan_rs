#![cfg(feature = "anki")]

use std::path::PathBuf;

use yomichan_rs::anki::DefinitionFormat;
use yomichan_rs::settings::core::{DictionaryDefinitionsCollapsible, DictionaryOptions};
use yomichan_rs::Yomichan;

fn resolve_live_db_path() -> PathBuf {
    if let Ok(path) = std::env::var("YOMICHAN_DB") {
        if !path.trim().is_empty() {
            return PathBuf::from(path);
        }
    }
    let home = std::env::var("HOME").expect("HOME env var should be set");
    PathBuf::from(home).join("Library/Application Support/yomichan_rs/db.ycd")
}

#[ignore]
#[test]
fn test_calar_anki_html_exact_1_to_1_match() {
    let db_path = resolve_live_db_path();
    assert!(
        db_path.exists(),
        "Expected live database at {} (or set YOMICHAN_DB)",
        db_path.display()
    );

    let ycd = Yomichan::new(&db_path).expect("failed to open db.ycd");

    // Configure Spanish + wty-es-en in memory only (never call save_settings()).
    {
        let opts_ptr = ycd.options();
        let mut opts = opts_ptr.write();
        let spanish_idx = opts
            .profiles
            .iter()
            .position(|(_, pf)| {
                let p = pf.read();
                p.options.general.language == "es"
                    && p.dictionaries()
                        .get("wty-es-en")
                        .is_some_and(|d| d.enabled)
            })
            .or_else(|| {
                opts.profiles
                    .iter()
                    .position(|(_, pf)| pf.read().options.general.language == "es")
            });

        if let Some(idx) = spanish_idx {
            opts.current_profile = idx;
        }
    }

    ycd.with_profile_mut(|profile| {
        profile.set_language("es");
        let dicts = profile.dictionaries_mut();
        if let Some(wty) = dicts.get_mut("wty-es-en") {
            wty.enabled = true;
        } else {
            dicts.insert(
                "wty-es-en".to_string(),
                DictionaryOptions {
                    name: "wty-es-en".to_string(),
                    alias: String::new(),
                    enabled: true,
                    allow_secondary_searches: true,
                    definitions_collapsible: DictionaryDefinitionsCollapsible::default(),
                    parts_of_speech_filter: true,
                    use_deinflections: true,
                    styles: None,
                },
            );
        }
    })
    .expect("failed to configure profile in memory");

    let search = ycd.search("calar").expect("search('calar') failed");
    let entry = search
        .segments
        .iter()
        .flat_map(|seg| seg.entries.iter())
        .find(|entry| entry.definitions.iter().any(|d| d.dictionary == "wty-es-en"))
        .expect("expected a 'calar' TermDictionaryEntry from wty-es-en");

    let actual = ycd
        .anki()
        .format_entry_definitions(entry, DefinitionFormat::Html);
    let expected =
        include_str!("fixtures/yomitan_chrome_calar_html_from_anki.html").trim_end_matches('\n');

    pretty_assertions::assert_eq!(actual, expected);
}
