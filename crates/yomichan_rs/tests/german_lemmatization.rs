use std::path::PathBuf;
use yomichan_rs::settings::core::SearchResolution;
use yomichan_rs::translator::types::FindTermsSortOrder;
use yomichan_rs::Yomichan;

fn open_german_db() -> Option<Yomichan> {
    let home = std::env::var("HOME").ok()?;
    let db_path = PathBuf::from(home).join("Documents/yomitan/de.ycd");
    if !db_path.exists() {
        return None;
    }
    let ycd = Yomichan::new(&db_path).ok()?;
    ycd.set_language("de").ok()?;
    ycd.set_parts_of_speech_filter(true).ok()?;
    ycd.set_search_resolution(SearchResolution::Word).ok()?;
    Some(ycd)
}

fn top_lemma(ycd: &Yomichan, surface: &str) -> Option<String> {
    let res = ycd.search(surface).ok()?;
    let seg = res.segments.iter().find(|s| !s.entries.is_empty())?;
    let entry = seg.entries.first()?;
    entry.headwords.first().map(|hw| hw.term.clone())
}

fn all_lemmas(ycd: &Yomichan, surface: &str) -> Vec<String> {
    let Ok(res) = ycd.search(surface) else {
        return vec![];
    };
    let Some(seg) = res.segments.iter().find(|s| !s.entries.is_empty()) else {
        return vec![];
    };
    seg.entries
        .iter()
        .filter_map(|e| e.headwords.first().map(|hw| hw.term.clone()))
        .collect()
}

#[test]
fn test_german_lemmatization_regressions_from_sao_ep2() {
    let Some(ycd) = open_german_db() else {
        eprintln!("Skipping German lemmatization integration test (~/Documents/yomitan/de.ycd not found)");
        return;
    };

    // Default Yomitan behavior (no sort_frequency_dictionary set):
    // gehört -> gehören (7 chars), hören (5 chars), hörnen (chain len 2).
    ycd.set_sort_frequency_dictionary(None).unwrap();
    assert_eq!(
        all_lemmas(&ycd, "gehört"),
        vec!["gehören", "hören", "hörnen"],
        "Expected Yomitan default order for 'gehört'"
    );

    let cases = [
        ("ist", "sein"),
        ("bin", "sein"),
        ("bist", "sein"),
        ("sind", "sein"),
        ("klingt", "klingen"),
        ("anzugreifen", "angreifen"),
        ("machen", "machen"),
    ];

    for (surface, expected) in cases {
        let got = top_lemma(&ycd, surface)
            .unwrap_or_else(|| panic!("No lookup result for German surface '{surface}'"));
        assert_eq!(
            got.to_lowercase(),
            expected.to_lowercase(),
            "Expected '{surface}' -> '{expected}', got '{got}'"
        );
    }

    // Explicit rank-based frequency sorting with Leipzig German (Germany) Web:
    // both gehört -> gehören and weißt -> wissen rank first.
    ycd.set_sort_frequency_dictionary(Some("Leipzig German (Germany) Web".to_string()))
        .unwrap();
    ycd.set_sort_frequency_dictionary_order(FindTermsSortOrder::Ascending)
        .unwrap();
    assert_eq!(all_lemmas(&ycd, "gehört"), vec!["gehören", "hören", "hörnen"]);
    assert_eq!(top_lemma(&ycd, "weißt").as_deref(), Some("wissen"));

    // Explicit frequency sorting with yzk-freq-de-v3 flips between rank-based and occurrence-based:
    // yzk-freq-de-v3 values are hören=100, gehören=686.
    ycd.set_sort_frequency_dictionary(Some("yzk-freq-de-v3".to_string()))
        .unwrap();
    ycd.set_sort_frequency_dictionary_order(FindTermsSortOrder::Ascending)
        .unwrap();
    assert_eq!(all_lemmas(&ycd, "gehört"), vec!["hören", "gehören", "hörnen"]);
    ycd.set_sort_frequency_dictionary_order(FindTermsSortOrder::Descending)
        .unwrap();
    assert_eq!(all_lemmas(&ycd, "gehört"), vec!["gehören", "hören", "hörnen"]);

    // Restore default before remaining checks
    ycd.set_sort_frequency_dictionary(None).unwrap();

    // "anderen" -> "anderer" must not include bogus 2-step "adjective declension" chains
    // routed through "andere", while preserving direct dictionary deinflection chains.
    let anderen_res = ycd.search("anderen").unwrap();
    let anderer_entry = anderen_res
        .segments
        .iter()
        .flat_map(|s| s.entries.iter())
        .find(|e| e.headwords.iter().any(|hw| hw.term == "anderer"))
        .expect("Expected 'anderer' entry when looking up 'anderen'");
    assert!(
        !anderer_entry.inflection_rule_chain_candidates.is_empty(),
        "Expected direct dictionary inflection chains for 'anderen' -> 'anderer'"
    );
    assert!(
        !anderer_entry.inflection_rule_chain_candidates.iter().any(|c| {
            c.inflection_rules
                .iter()
                .any(|r| r.name == "adjective declension")
        }),
        "Unexpected chained 'adjective declension' rule on 'anderer': {:?}",
        anderer_entry.inflection_rule_chain_candidates
    );

    // Multi-word sentence must not slice mid-word into separable verb "zumachen"
    let res = ycd.search("Machen wir zusammen!").unwrap();
    let lemmas: Vec<String> = res
        .segments
        .iter()
        .filter_map(|s| s.entries.first().and_then(|e| e.headwords.first()))
        .map(|hw| hw.term.to_lowercase())
        .collect();
    assert!(
        !lemmas.contains(&"zumachen".to_string()),
        "Unexpected false separable verb 'zumachen' in {lemmas:?}"
    );
    assert!(lemmas.contains(&"machen".to_string()), "Missing 'machen' in {lemmas:?}");
    assert!(lemmas.contains(&"zusammen".to_string()), "Missing 'zusammen' in {lemmas:?}");

    // Foreign/proper words must not emit 1-char Latin garbage like 'A', 'C', 'Go', 'Be'
    for sentence in ["Mein Name ist Aegil.", "Congratulations.", "Good job."] {
        if let Ok(res) = ycd.search(sentence) {
            for seg in &res.segments {
                if seg.entries.is_empty() {
                    continue;
                }
                let lemma = &seg.entries[0].headwords[0].term;
                assert!(
                    lemma.chars().count() > 1,
                    "Unexpected 1-char lemma '{lemma}' (from '{}') in '{sentence}'",
                    seg.text
                );
            }
        }
    }

    // Frequency API check
    let freqs = ycd.get_frequencies("sein").unwrap();
    assert!(!freqs.is_empty(), "Expected frequencies for 'sein'");
    assert!(
        freqs.iter().any(|f| f.normalized > 0.9),
        "Expected high normalized frequency for 'sein', got {freqs:?}"
    );

    // "Wäre" must return only the verb "sein" (no "Ware", no "sein" determiner "his",
    // and no bogus "preterite -> present indicative" chain).
    assert_eq!(all_lemmas(&ycd, "Wäre"), vec!["sein"]);
    let waere_res = ycd.search("Wäre").unwrap();
    let waere_entry = &waere_res
        .segments
        .iter()
        .find(|s| !s.entries.is_empty())
        .expect("Expected segment for 'Wäre'")
        .entries[0];
    assert!(
        waere_entry.headwords[0]
            .word_classes
            .iter()
            .any(|wc| wc == "v"),
        "Expected 'Wäre' -> 'sein' to have verb word class, got {:?}",
        waere_entry.headwords[0].word_classes
    );
    assert!(
        !waere_entry.inflection_rule_chain_candidates.iter().any(|c| {
            c.inflection_rules.iter().any(|r| r.name == "preterite")
                && c.inflection_rules
                    .iter()
                    .any(|r| r.name == "present indicative")
        }),
        "Unexpected 'preterite -> present indicative' chain on 'Wäre': {:?}",
        waere_entry.inflection_rule_chain_candidates
    );

    // "wollte" must resolve to verb "wollen", not adjective "wollen"
    let wollte_res = ycd.search("wollte").unwrap();
    let wollte_entries = &wollte_res
        .segments
        .iter()
        .find(|s| !s.entries.is_empty())
        .expect("Expected segment for 'wollte'")
        .entries;
    assert!(
        wollte_entries.iter().any(|e| {
            e.headwords
                .iter()
                .any(|hw| hw.term == "wollen" && hw.word_classes.iter().any(|wc| wc == "v"))
        }),
        "Expected verb 'wollen' for 'wollte'"
    );
    assert!(
        !wollte_entries.iter().any(|e| {
            e.headwords.iter().any(|hw| {
                hw.term == "wollen"
                    && hw.word_classes.iter().any(|wc| wc == "adj")
                    && !hw.word_classes.iter().any(|wc| wc == "v")
            })
        }),
        "Unexpected adjective 'wollen' for verbal form 'wollte'"
    );

    // Non-verbal pronouns and adverbs must not be dropped by verbal POS filtering
    assert!(
        !all_lemmas(&ycd, "mich").is_empty(),
        "Expected results for pronoun 'mich'"
    );
    let lieber_lemmas = all_lemmas(&ycd, "lieber");
    assert!(
        lieber_lemmas
            .iter()
            .any(|t| matches!(t.as_str(), "lieber" | "gern" | "lieb")),
        "Expected 'lieber'/'gern'/'lieb' for 'lieber', got {lieber_lemmas:?}"
    );
}
