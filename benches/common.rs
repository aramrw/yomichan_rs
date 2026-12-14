#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::Arc;

use chrono::Local;
use compact_str::CompactString;
use indexmap::IndexMap;
use rusqlite::params;
use yomichan_importer::dictionary_data::{
    FreqObjectData, GenericFreqData, Pitch, TermMetaFreqDataMatchType, TermMetaFreqDataWithReading,
    TermMetaModeType, TermMetaPitchData,
};
use yomichan_importer::structured_content::{TermGlossaryContentGroup, TermGlossaryGroupType};
use yomichan_importer::dictionary_database::TermSourceMatchType;
use yomichan_rs::database::dictionary_database::{
    DatabaseMetaFrequency, DatabaseMetaPitch, DatabaseTag, DatabaseTermEntry, DictionaryDatabase,
};
use yomichan_rs::database::dictionary_importer::{
    DictionarySummary, MetaCounts, SummaryCounts, SummaryItemCount, SummaryMetaCount,
};
use yomichan_rs::settings::core::{
    DictionaryDefinitionsCollapsible, DictionaryOptions, ProfileOptions, SearchResolution,
    YomichanOptions,
};
use yomichan_rs::translator::core::FindTermsMode;
use yomichan_rs::translator::types::{
    FindTermDictionary, FindTermsOptions, TermEnabledDictionaryMap,
};
use yomichan_rs::FastIndexMap;

pub const MAIN_DICT: &str = "JMdictSynth";
pub const SECOND_DICT: &str = "ShinmeikaiSynth";
pub const THIRD_DICT: &str = "WiktionarySynth";
pub const FREQ_DICT: &str = "FreqSynth";
pub const PITCH_DICT: &str = "PitchSynth";

pub const BENCH_SENTENCE: &str =
    "昨日友達と一緒に美味しいラーメンを食べさせられたくなかったのに結局全部食べた";

pub struct TempSyntheticDb {
    pub path: PathBuf,
    pub db: Arc<DictionaryDatabase>,
    pub profile_options: ProfileOptions,
}

impl Drop for TempSyntheticDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let wal = PathBuf::from(format!("{}-wal", self.path.display()));
        let shm = PathBuf::from(format!("{}-shm", self.path.display()));
        let _ = std::fs::remove_file(wal);
        let _ = std::fs::remove_file(shm);
    }
}

fn rev(s: &str) -> String {
    s.chars().rev().collect()
}

fn glossary_html(html: &str) -> Vec<TermGlossaryGroupType> {
    vec![TermGlossaryGroupType::Content(TermGlossaryContentGroup {
        html: CompactString::from(html),
    })]
}

pub fn build_synthetic_db(name_prefix: &str, filler_terms: usize) -> TempSyntheticDb {
    let pid = std::process::id();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("{name_prefix}_{pid}_{ts}.ycd"));
    let _ = std::fs::remove_file(&path);

    let db = Arc::new(DictionaryDatabase::try_new(&path).expect("failed to create synthetic ycd"));
    db.begin_import_session().expect("begin_import_session");

    {
        let conn = db.conn.lock();
        conn.execute_batch("BEGIN IMMEDIATE;").expect("BEGIN");

        let mut insert_summary = conn
            .prepare_cached("INSERT OR REPLACE INTO summaries (title, data) VALUES (?, ?)")
            .expect("prepare summaries");
        let mut insert_tag = conn
            .prepare_cached("INSERT OR REPLACE INTO tags (id, name, dictionary, data) VALUES (?, ?, ?, ?)")
            .expect("prepare tags");
        let mut insert_term = conn
            .prepare_cached(
                "INSERT OR REPLACE INTO terms (id, expression, reading, expression_reverse, reading_reverse, sequence, dictionary, data) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .expect("prepare terms");
        let mut insert_meta = conn
            .prepare_cached(
                "INSERT OR REPLACE INTO term_meta (id, term, mode, dictionary, data) VALUES (?, ?, ?, ?, ?)",
            )
            .expect("prepare term_meta");

        let now = Local::now();
        for (title, term_count, freq_count, pitch_count) in [
            (MAIN_DICT, filler_terms.min(u16::MAX as usize) as u16, 0u32, 0u32),
            (SECOND_DICT, 512, 0, 0),
            (THIRD_DICT, 512, 0, 0),
            (FREQ_DICT, 0, 1024, 0),
            (PITCH_DICT, 0, 0, 1024),
        ] {
            let summary = DictionarySummary {
                title: title.to_string(),
                revision: "2026.12".to_string(),
                sequenced: Some(title == MAIN_DICT),
                minimum_yomitan_version: None,
                version: Some(3),
                import_date: now,
                prefix_wildcards_supported: true,
                counts: SummaryCounts {
                    terms: SummaryItemCount { total: term_count },
                    term_meta: SummaryMetaCount {
                        total: (freq_count + pitch_count) as u16,
                        meta: MetaCounts {
                            freq: freq_count,
                            pitch: pitch_count,
                            ipa: 0,
                        },
                    },
                    kanji: SummaryItemCount { total: 0 },
                    kanji_meta: SummaryMetaCount {
                        total: 0,
                        meta: MetaCounts::default(),
                    },
                    tag_meta: SummaryItemCount { total: 10 },
                    media: SummaryItemCount { total: 0 },
                },
                styles: String::new(),
            };
            let blob = native_model::encode(&summary).expect("encode summary");
            insert_summary.execute(params![title, blob]).expect("insert summary");
        }

        // Insert part-of-speech & note tags for all term dicts
        let tag_defs = [
            ("v1", "partOfSpeech", 1i64, 10i128, "Ichidan verb"),
            ("v5k", "partOfSpeech", 2, 10, "Godan verb with ku ending"),
            ("v5m", "partOfSpeech", 3, 10, "Godan verb with mu ending"),
            ("v5r", "partOfSpeech", 4, 10, "Godan verb with ru ending"),
            ("v5s", "partOfSpeech", 5, 10, "Godan verb with su ending"),
            ("adj-i", "partOfSpeech", 6, 10, "I-adjective"),
            ("n", "partOfSpeech", 7, 10, "Noun"),
            ("adv", "partOfSpeech", 8, 10, "Adverb"),
            ("prt", "partOfSpeech", 9, 10, "Particle"),
            ("uk", "misc", 20, 0, "Usually kana"),
            ("col", "misc", 21, 0, "Colloquial"),
        ];
        for dict in [MAIN_DICT, SECOND_DICT, THIRD_DICT] {
            for (name, category, order, score, notes) in tag_defs {
                let id = format!("{dict}::{name}");
                let tag = DatabaseTag {
                    id: id.clone(),
                    name: name.to_string(),
                    category: category.to_string(),
                    order,
                    notes: notes.to_string(),
                    score,
                    dictionary: dict.to_string(),
                };
                let blob = native_model::encode(&tag).expect("encode tag");
                insert_tag
                    .execute(params![id, name, dict, blob])
                    .expect("insert tag");
            }
        }

        // Core realistic vocabulary covering the benchmark sentences and inflections
        let core_terms: [(&str, &str, &str, &str, i64, &str); 25] = [
            ("食べる", "たべる", "v1", "v1", 1001, "<span>to eat</span>"),
            ("飲む", "のむ", "v5m", "v5m", 1002, "<span>to drink</span>"),
            ("歩く", "あるく", "v5k", "v5k", 1003, "<span>to walk</span>"),
            ("面白い", "おもしろい", "adj-i", "adj-i", 1004, "<span>interesting; funny</span>"),
            ("昨日", "きのう", "n", "n", 1005, "<span>yesterday</span>"),
            ("友達", "ともだち", "n", "n", 1006, "<span>friend</span>"),
            ("一緒", "いっしょ", "n", "n", 1007, "<span>together</span>"),
            ("美味しい", "おいしい", "adj-i", "adj-i", 1008, "<span>delicious</span>"),
            ("ラーメン", "らーめん", "n", "n uk", 1009, "<span>ramen</span>"),
            ("結局", "けっきょく", "adv", "adv", 1010, "<span>after all; eventually</span>"),
            ("全部", "ぜんぶ", "n", "n", 1011, "<span>all; entire</span>"),
            ("しまう", "しまう", "v5u", "v5r", 1012, "<span>to finish; end up doing</span>"),
            ("学校", "がっこう", "n", "n", 1013, "<span>school</span>"),
            ("行く", "いく", "v5k-s", "v5k", 1014, "<span>to go</span>"),
            ("見る", "みる", "v1", "v1", 1015, "<span>to see; look</span>"),
            ("話す", "はなす", "v5s", "v5s", 1016, "<span>to speak</span>"),
            ("書く", "かく", "v5k", "v5k", 1017, "<span>to write</span>"),
            ("考える", "かんがえる", "v1", "v1", 1018, "<span>to think</span>"),
            ("作る", "つくる", "v5r", "v5r", 1019, "<span>to make</span>"),
            ("使う", "つかう", "v5u", "v5r", 1020, "<span>to use</span>"),
            ("静か", "しずか", "adj-na", "n", 1021, "<span>quiet</span>"),
            ("と", "と", "prt", "prt", 1022, "<span>and; with</span>"),
            ("に", "に", "prt", "prt", 1023, "<span>at; to; in</span>"),
            ("を", "を", "prt", "prt", 1024, "<span>direct object marker</span>"),
            ("のに", "のに", "prt", "prt", 1025, "<span>even though</span>"),
        ];

        for (idx, (expr, read, rules, dtags, seq, html)) in core_terms.iter().enumerate() {
            // Insert across MAIN_DICT (with sequences) and SECOND_DICT + THIRD_DICT (matching term+reading)
            for (dict_idx, dict) in [MAIN_DICT, SECOND_DICT, THIRD_DICT].iter().enumerate() {
                let id = format!("core_{dict_idx}_{idx}");
                let seq_opt = if *dict == MAIN_DICT {
                    Some(*seq as i128)
                } else {
                    None
                };
                let entry = DatabaseTermEntry {
                    id: id.clone(),
                    expression: (*expr).to_string(),
                    reading: (*read).to_string(),
                    expression_reverse: rev(expr),
                    reading_reverse: rev(read),
                    definition_tags: Some((*dtags).to_string()),
                    tags: None,
                    rules: (*rules).to_string(),
                    score: 100 - (dict_idx as i128) * 10,
                    glossary: glossary_html(&format!("<div class=\"dict-{dict_idx}\">{html} ({dict})</div>")),
                    sequence: seq_opt,
                    term_tags: None,
                    dictionary: (*dict).to_string(),
                    file_path: "term_bank_1.json".to_string(),
                };
                let blob = native_model::encode(&entry).expect("encode core term");
                insert_term
                    .execute(params![
                        id,
                        *expr,
                        *read,
                        entry.expression_reverse,
                        entry.reading_reverse,
                        seq_opt.map(|s| s as i64),
                        *dict,
                        blob
                    ])
                    .expect("insert core term");
            }

            // Add freq and pitch metadata for every core term
            let freq_id = format!("freq_core_{idx}");
            let freq = DatabaseMetaFrequency {
                id: freq_id.clone(),
                freq_expression: (*expr).to_string(),
                mode: TermMetaModeType::Freq,
                data: TermMetaFreqDataMatchType::WithReading(TermMetaFreqDataWithReading {
                    reading: (*read).to_string(),
                    frequency: GenericFreqData::Object(FreqObjectData {
                        value: (idx as i128 + 1) * 50,
                        display_value: Some(format!("#{}", (idx + 1) * 50)),
                    }),
                }),
                dictionary: FREQ_DICT.to_string(),
            };
            insert_meta
                .execute(params![
                    freq_id,
                    *expr,
                    "freq",
                    FREQ_DICT,
                    native_model::encode(&freq).expect("encode freq")
                ])
                .expect("insert freq");

            let pitch_id = format!("pitch_core_{idx}");
            let pitch = DatabaseMetaPitch {
                id: pitch_id.clone(),
                pitch_expression: (*expr).to_string(),
                mode: TermMetaModeType::Pitch,
                data: TermMetaPitchData {
                    reading: (*read).to_string(),
                    pitches: vec![Pitch {
                        position: (idx % 3) as u8,
                        nasal: None,
                        devoice: None,
                        tags: None,
                    }],
                },
                dictionary: PITCH_DICT.to_string(),
            };
            insert_meta
                .execute(params![
                    pitch_id,
                    *expr,
                    "pitch",
                    PITCH_DICT,
                    native_model::encode(&pitch).expect("encode pitch")
                ])
                .expect("insert pitch");
        }

        // High-contention homographs: 20 definitions across 3 dictionaries (stresses dedup/merge/tag flagging)
        let homographs = [
            ("掛ける", "かける", 2001i64),
            ("駆ける", "かける", 2002i64),
            ("欠ける", "かける", 2003i64),
            ("懸ける", "かける", 2004i64),
            ("取る", "とる", 2005i64),
            ("撮る", "とる", 2006i64),
            ("採る", "とる", 2007i64),
        ];
        for (h_idx, (expr, read, seq)) in homographs.iter().enumerate() {
            for def_i in 0..9 {
                let dict = match def_i % 3 {
                    0 => MAIN_DICT,
                    1 => SECOND_DICT,
                    _ => THIRD_DICT,
                };
                let id = format!("homo_{h_idx}_{def_i}");
                let seq_opt = if dict == MAIN_DICT { Some(*seq) } else { None };
                let html = format!(
                    "<ul><li>Sense {} for {} ({})</li><li><span>Secondary clause</span></li></ul>",
                    def_i + 1,
                    expr,
                    dict
                );
                let entry = DatabaseTermEntry {
                    id: id.clone(),
                    expression: (*expr).to_string(),
                    reading: (*read).to_string(),
                    expression_reverse: rev(expr),
                    reading_reverse: rev(read),
                    definition_tags: Some("v1 col".to_string()),
                    tags: None,
                    rules: "v1".to_string(),
                    score: 90 - (def_i as i128),
                    glossary: glossary_html(&html),
                    sequence: seq_opt.map(|s| s as i128),
                    term_tags: None,
                    dictionary: dict.to_string(),
                    file_path: "term_bank_homo.json".to_string(),
                };
                let blob = native_model::encode(&entry).expect("encode homograph");
                insert_term
                    .execute(params![
                        id,
                        *expr,
                        *read,
                        entry.expression_reverse,
                        entry.reading_reverse,
                        seq_opt,
                        dict,
                        blob
                    ])
                    .expect("insert homograph");
            }

            let freq_id = format!("freq_homo_{h_idx}");
            let freq = DatabaseMetaFrequency {
                id: freq_id.clone(),
                freq_expression: (*expr).to_string(),
                mode: TermMetaModeType::Freq,
                data: TermMetaFreqDataMatchType::WithReading(TermMetaFreqDataWithReading {
                    reading: (*read).to_string(),
                    frequency: GenericFreqData::Integer(300 + (h_idx as i128) * 120),
                }),
                dictionary: FREQ_DICT.to_string(),
            };
            insert_meta
                .execute(params![
                    freq_id,
                    *expr,
                    "freq",
                    FREQ_DICT,
                    native_model::encode(&freq).expect("encode homo freq")
                ])
                .expect("insert homo freq");
        }

        // Filler terms for realistic SQLite B-tree depth
        for i in 0..filler_terms {
            let expr = format!("語彙{i:05}");
            let read = format!("ごい{i:05}");
            let id = format!("fill_{i}");
            let seq = 100_000i64 + i as i64;
            let entry = DatabaseTermEntry {
                id: id.clone(),
                expression: expr.clone(),
                reading: read.clone(),
                expression_reverse: rev(&expr),
                reading_reverse: rev(&read),
                definition_tags: Some("n".to_string()),
                tags: None,
                rules: "n".to_string(),
                score: 1,
                glossary: glossary_html("<span>synthetic filler entry</span>"),
                sequence: Some(seq as i128),
                term_tags: None,
                dictionary: MAIN_DICT.to_string(),
                file_path: "term_bank_fill.json".to_string(),
            };
            let blob = native_model::encode(&entry).expect("encode filler");
            insert_term
                .execute(params![
                    id,
                    expr,
                    read,
                    entry.expression_reverse,
                    entry.reading_reverse,
                    seq,
                    MAIN_DICT,
                    blob
                ])
                .expect("insert filler");
        }

        conn.execute_batch("COMMIT;").expect("COMMIT");
    }

    db.end_import_session().expect("end_import_session");

    // Build matching ProfileOptions and persist into settings so Yomichan::new(&path) also works out of the box
    let mut ycd_opts = YomichanOptions::new();
    let profile_options = {
        let profile = ycd_opts.get_current_profile().expect("default profile");
        profile.with_ptr_mut(|p| {
            let opts = p.options_mut();
            opts.general.language = "ja".to_string();
            opts.general.main_dictionary = MAIN_DICT.to_string();
            opts.general.sort_frequency_dictionary = Some(FREQ_DICT.to_string());
            opts.general.result_output_mode = FindTermsMode::Merge;
            opts.translation.search_resolution = SearchResolution::Word;

            let mut dicts = IndexMap::new();
            for (title, secondary) in [
                (MAIN_DICT, false),
                (SECOND_DICT, true),
                (THIRD_DICT, true),
                (FREQ_DICT, false),
                (PITCH_DICT, false),
            ] {
                dicts.insert(
                    title.to_string(),
                    DictionaryOptions {
                        name: title.to_string(),
                        alias: title.to_string(),
                        enabled: true,
                        allow_secondary_searches: secondary,
                        definitions_collapsible: DictionaryDefinitionsCollapsible::Expanded,
                        parts_of_speech_filter: true,
                        use_deinflections: true,
                        styles: None,
                    },
                );
            }
            *opts.dictionaries_mut() = dicts;
        });
        let opts = profile.read().options().clone();
        opts
    };

    let settings_blob = native_model::encode(&ycd_opts).expect("encode YomichanOptions");
    db.set_settings(&settings_blob).expect("set_settings");

    TempSyntheticDb {
        path,
        db,
        profile_options,
    }
}

pub fn make_find_terms_options(
    _mode: FindTermsMode,
    profile: &ProfileOptions,
) -> FindTermsOptions {
    let mut enabled_dictionary_map = TermEnabledDictionaryMap::default();
    let mut idx = 0usize;
    for (_, dict) in &profile.dictionaries {
        if !dict.enabled {
            continue;
        }
        enabled_dictionary_map.insert(
            dict.name.clone(),
            FindTermDictionary {
                index: idx,
                alias: dict.alias.clone(),
                allow_secondary_searches: dict.allow_secondary_searches,
                parts_of_speech_filter: dict.parts_of_speech_filter,
                use_deinflections: dict.use_deinflections,
            },
        );
        idx += 1;
    }

    // Ensure FastIndexMap is exercised cleanly
    let _check: &FastIndexMap<String, FindTermDictionary> = &enabled_dictionary_map;

    FindTermsOptions {
        match_type: TermSourceMatchType::Exact,
        deinflect: true,
        primary_reading: String::new(),
        main_dictionary: profile.general.main_dictionary.clone(),
        sort_frequency_dictionary: profile.general.sort_frequency_dictionary.clone(),
        sort_frequency_dictionary_order: profile.general.sort_frequency_dictionary_order,
        remove_non_japanese_characters: !profile.scanning.alphanumeric,
        text_replacements: vec![],
        enabled_dictionary_map,
        exclude_dictionary_definitions: None,
        search_resolution: profile.translation.search_resolution,
        language: profile.general.language.clone(),
    }
}
