use std::path::PathBuf;
use yomichan_rs::settings::core::SearchResolution;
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

#[test]
fn test_german_lemmatization_regressions_from_sao_ep2() {
    let Some(ycd) = open_german_db() else {
        eprintln!("Skipping German lemmatization integration test (~/Documents/yomitan/de.ycd not found)");
        return;
    };

    let cases = [
        ("ist", "sein"),
        ("bin", "sein"),
        ("bist", "sein"),
        ("sind", "sein"),
        ("weißt", "wissen"),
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
}
