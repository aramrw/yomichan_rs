use crate::backend::Backend;
use crate::database::dictionary_database::{
    DatabaseKanjiEntry, DatabaseMetaFrequency, DatabaseMetaMatchType, DatabaseMetaPhonetic,
    DatabaseMetaPitch, DatabaseTag, DatabaseTermEntry, DictionaryDatabase,
};
use crate::settings::core::{DictionaryDefinitionsCollapsible, DictionaryOptions, YomichanProfile};
use crate::utils::errors::{ImportError, ImportZipError};
use crate::Ptr;
use crate::Yomichan;

use yomichan_importer::dictionary_data::{
    FreqObjectData, GenericFreqData, Pitch as DictionaryPitch, TermMetaFreqDataMatchType,
    TermMetaFreqDataWithReading, TermMetaModeType, TermMetaPitchData, VecNumOrNum,
};
use yomichan_importer::dictionary_database::{
    DictionaryTag, PhoneticTranscription, TermMetaPhoneticData, TermPronunciationMatchType,
};
use yomichan_importer::structured_content::{
    TermGlossaryContentGroup, TermGlossaryDeinflection, TermGlossaryGroupType,
};
use indexmap::IndexMap;
use native_model::{encode, native_model};
use rusqlite::params;
use tracing;

use chrono::prelude::*;

use serde::{Deserialize, Serialize};

use rayon::prelude::*;

use std::path::Path;
use std::sync::Arc;

pub const CHUNKS: usize = 999;

/// Progress snapshot emitted while importing one or more Yomitan dictionary `.zip` files.
#[derive(Clone, Debug)]
pub struct ImportProgress {
    pub file_index: usize,
    pub total_files: usize,
    pub dictionary_name: String,
    pub stage: String,
    /// Overall completion percentage in `0.0..=100.0`.
    pub percent: f32,
}

impl Yomichan {
    /// Imports one or more Yomitan dictionary ZIP files into the database.
    pub fn import_dictionaries<P: AsRef<Path> + Send + Sync>(
        &self,
        zip_paths: &[P],
    ) -> Result<(), ImportError> {
        self.import_dictionaries_with_progress(zip_paths, |_| {})
    }

    /// Imports one or more Yomitan dictionary ZIP files, invoking `on_progress` as each
    /// archive is parsed, mapped, and written to SQLite.
    pub fn import_dictionaries_with_progress<P, F>(
        &self,
        zip_paths: &[P],
        on_progress: F,
    ) -> Result<(), ImportError>
    where
        P: AsRef<Path> + Send + Sync,
        F: Fn(ImportProgress) + Send + Sync,
    {
        if zip_paths.is_empty() {
            return Ok(());
        }
        ImportZipError::check_zip_paths(zip_paths)?;

        let current_profile = self.options().read().get_current_profile()?;
        let total_files = zip_paths.len();

        self.db.begin_import_session()?;
        let mut imported = Vec::with_capacity(total_files);
        for (idx, path) in zip_paths.iter().enumerate() {
            let file_label = path
                .as_ref()
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("dictionary.zip")
                .to_string();
            let base = (idx as f32 / total_files as f32) * 100.0;
            let span = 100.0 / total_files as f32;

            let emit = |sub_frac: f32, dict_name: &str, stage: &str| {
                on_progress(ImportProgress {
                    file_index: idx,
                    total_files,
                    dictionary_name: dict_name.to_string(),
                    stage: stage.to_string(),
                    percent: (base + span * sub_frac.clamp(0.0, 1.0)).clamp(0.0, 99.0),
                });
            };

            let res = import_dictionary_with_term_count_progress(
                path,
                self.db.clone(),
                current_profile.clone(),
                &file_label,
                &emit,
            );
            match res {
                Ok(pair) => imported.push(pair),
                Err(err) => {
                    let _ = self.db.end_import_session();
                    return Err(err);
                }
            }
        }
        self.db.end_import_session()?;

        on_progress(ImportProgress {
            file_index: total_files.saturating_sub(1),
            total_files,
            dictionary_name: imported
                .last()
                .map(|(o, _)| o.name.clone())
                .unwrap_or_default(),
            stage: "Saving settings…".to_string(),
            percent: 98.0,
        });

        let first_with_terms = imported
            .iter()
            .find(|(_, term_count)| *term_count > 0)
            .map(|(opt, _)| opt.name.clone());

        let dictionary_opts: IndexMap<String, DictionaryOptions> = imported
            .into_iter()
            .map(|(opt, _)| (opt.name.clone(), opt))
            .collect();

        current_profile.with_ptr_mut(|current_profile| {
            let main_dictionary = current_profile.get_main_dictionary();
            if main_dictionary.is_empty() {
                if let Some(name) = first_with_terms.or_else(|| dictionary_opts.keys().next().cloned())
                {
                    current_profile.set_main_dictionary(name);
                }
            }
            current_profile.extend_dictionaries(dictionary_opts);
        });

        let options = self.options().read().clone();
        let data_blob = encode(&options).expect("Failed to encode YomichanOptions");

        self.db
            .conn
            .lock()
            .execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)",
                params!["options", data_blob],
            )
            .expect("Failed to update options");
        self.backend.scanner.clear_caches();

        on_progress(ImportProgress {
            file_index: total_files.saturating_sub(1),
            total_files,
            dictionary_name: String::new(),
            stage: "Import complete".to_string(),
            percent: 100.0,
        });

        Ok(())
    }
}

impl Backend {
    pub fn import_dictionaries_internal<P: AsRef<Path> + Send + Sync>(
        zip_paths: &[P],
        current_profile: Ptr<YomichanProfile>,
        db: Arc<DictionaryDatabase>,
    ) -> Result<(), ImportError> {
        if zip_paths.is_empty() {
            return Ok(());
        }
        ImportZipError::check_zip_paths(zip_paths)?;

        db.begin_import_session()?;
        let imported_res: Result<Vec<(DictionaryOptions, usize)>, ImportError> = zip_paths
            .par_iter()
            .map(|path| import_dictionary_with_term_count(path, db.clone(), current_profile.clone()))
            .collect();
        let end_res = db.end_import_session();
        let imported = imported_res?;
        end_res?;

        let first_with_terms = imported
            .iter()
            .find(|(_, term_count)| *term_count > 0)
            .map(|(opt, _)| opt.name.clone());

        let dictionary_opts: IndexMap<String, DictionaryOptions> = imported
            .into_iter()
            .map(|(opt, _)| (opt.name.clone(), opt))
            .collect();

        current_profile.with_ptr_mut(|current_profile| {
            let main_dictionary = current_profile.get_main_dictionary();
            if main_dictionary.is_empty() {
                if let Some(name) = first_with_terms.or_else(|| dictionary_opts.keys().next().cloned())
                {
                    current_profile.set_main_dictionary(name);
                }
            }
            current_profile.extend_dictionaries(dictionary_opts);
        });

        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[native_model(id = 1, version = 1, with = native_model::postcard_1_0::PostCard)]
pub struct DictionarySummary {
    pub title: String,
    pub revision: String,
    pub sequenced: Option<bool>,
    pub minimum_yomitan_version: Option<String>,
    pub version: Option<u8>,
    pub import_date: DateTime<Local>,
    pub prefix_wildcards_supported: bool,
    pub counts: SummaryCounts,
    pub styles: String,
}

struct SerializedTerm {
    id: String,
    expression: String,
    reading: String,
    expression_reverse: String,
    reading_reverse: String,
    sequence: Option<i64>,
    dictionary: String,
    data: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SummaryCounts {
    pub terms: SummaryItemCount,
    pub term_meta: SummaryMetaCount,
    pub kanji: SummaryItemCount,
    pub kanji_meta: SummaryMetaCount,
    pub tag_meta: SummaryItemCount,
    pub media: SummaryItemCount,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SummaryItemCount {
    pub total: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SummaryMetaCount {
    pub total: u16,
    pub meta: MetaCounts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
pub struct MetaCounts {
    pub freq: u32,
    pub pitch: u32,
    pub ipa: u32,
}

pub fn import_dictionary<P: AsRef<Path>>(
    zip_path: P,
    db: Arc<DictionaryDatabase>,
    current_profile: Ptr<YomichanProfile>,
) -> Result<DictionaryOptions, ImportError> {
    db.begin_import_session()?;
    let res = import_dictionary_with_term_count(zip_path, db.clone(), current_profile);
    let end_res = db.end_import_session();
    let (opts, _) = res?;
    end_res?;
    Ok(opts)
}

fn import_dictionary_with_term_count<P: AsRef<Path>>(
    zip_path: P,
    db: Arc<DictionaryDatabase>,
    current_profile: Ptr<YomichanProfile>,
) -> Result<(DictionaryOptions, usize), ImportError> {
    import_dictionary_with_term_count_progress(zip_path, db, current_profile, "", &|_, _, _| {})
}

fn import_dictionary_with_term_count_progress<P: AsRef<Path>>(
    zip_path: P,
    db: Arc<DictionaryDatabase>,
    _current_profile: Ptr<YomichanProfile>,
    file_label: &str,
    on_step: &dyn Fn(f32, &str, &str),
) -> Result<(DictionaryOptions, usize), ImportError> {
    on_step(0.05, file_label, "Parsing ZIP archive…");
    let external_data = yomichan_importer::import_dictionary(&zip_path)?;
    tracing::info!(
        "Mapping dictionary data for: {}",
        external_data.summary.title
    );
    let dict_name = external_data.summary.title.clone();
    on_step(0.25, &dict_name, "Mapping entries…");

    let tag_list: Vec<DatabaseTag> = external_data
        .tag_list
        .into_par_iter()
        .map(|t| DatabaseTag {
            id: t.id,
            name: t.name,
            category: t.category,
            order: t.order,
            notes: t.notes,
            score: t.score,
            dictionary: t.dictionary,
        })
        .collect();

    let kanji_meta_list: Vec<DatabaseMetaFrequency> = external_data
        .kanji_meta_list
        .into_par_iter()
        .map(|m| DatabaseMetaFrequency {
            id: m.id,
            freq_expression: m.freq_expression,
            mode: match m.mode {
                yomichan_importer::dictionary_data::TermMetaModeType::Freq => TermMetaModeType::Freq,
                yomichan_importer::dictionary_data::TermMetaModeType::Pitch => TermMetaModeType::Pitch,
                yomichan_importer::dictionary_data::TermMetaModeType::Ipa => TermMetaModeType::Ipa,
            },
            data: match m.data {
                yomichan_importer::dictionary_data::TermMetaFreqDataMatchType::WithReading(wr) => {
                    TermMetaFreqDataMatchType::WithReading(TermMetaFreqDataWithReading {
                        reading: wr.reading,
                        frequency: match wr.frequency {
                            yomichan_importer::dictionary_data::GenericFreqData::Object(obj) => {
                                GenericFreqData::Object(FreqObjectData {
                                    value: obj.value,
                                    display_value: obj.display_value,
                                })
                            }
                            yomichan_importer::dictionary_data::GenericFreqData::Integer(i) => {
                                GenericFreqData::Integer(i)
                            }
                            yomichan_importer::dictionary_data::GenericFreqData::String(s) => {
                                GenericFreqData::String(s)
                            }
                        },
                    })
                }
                yomichan_importer::dictionary_data::TermMetaFreqDataMatchType::Generic(g) => {
                    TermMetaFreqDataMatchType::Generic(match g {
                        yomichan_importer::dictionary_data::GenericFreqData::Object(obj) => {
                            GenericFreqData::Object(FreqObjectData {
                                value: obj.value,
                                display_value: obj.display_value,
                            })
                        }
                        yomichan_importer::dictionary_data::GenericFreqData::Integer(i) => {
                            GenericFreqData::Integer(i)
                        }
                        yomichan_importer::dictionary_data::GenericFreqData::String(s) => {
                            GenericFreqData::String(s)
                        }
                    })
                }
            },
            dictionary: m.dictionary,
        })
        .collect();

    let kanji_list: Vec<DatabaseKanjiEntry> = external_data
        .kanji_list
        .into_par_iter()
        .map(|k| DatabaseKanjiEntry {
            character: k.character,
            onyomi: k.onyomi,
            kunyomi: k.kunyomi,
            tags: k.tags,
            meanings: k.meanings,
            stats: k.stats,
            dictionary: k.dictionary,
        })
        .collect();

    let term_meta_list: Vec<DatabaseMetaMatchType> = external_data.term_meta_list.into_par_iter().map(|m| match m {
        yomichan_importer::dictionary_database::DatabaseMetaMatchType::Frequency(f) => DatabaseMetaMatchType::Frequency(DatabaseMetaFrequency {
            id: f.id, freq_expression: f.freq_expression, mode: match f.mode {
                yomichan_importer::dictionary_data::TermMetaModeType::Freq => TermMetaModeType::Freq,
                yomichan_importer::dictionary_data::TermMetaModeType::Pitch => TermMetaModeType::Pitch,
                yomichan_importer::dictionary_data::TermMetaModeType::Ipa => TermMetaModeType::Ipa,
            },
            data: match f.data {
                yomichan_importer::dictionary_data::TermMetaFreqDataMatchType::WithReading(wr) => TermMetaFreqDataMatchType::WithReading(TermMetaFreqDataWithReading {
                    reading: wr.reading, frequency: match wr.frequency {
                        yomichan_importer::dictionary_data::GenericFreqData::Object(obj) => GenericFreqData::Object(FreqObjectData { value: obj.value, display_value: obj.display_value }),
                        yomichan_importer::dictionary_data::GenericFreqData::Integer(i) => GenericFreqData::Integer(i),
                        yomichan_importer::dictionary_data::GenericFreqData::String(s) => GenericFreqData::String(s),
                    },
                }),
                yomichan_importer::dictionary_data::TermMetaFreqDataMatchType::Generic(g) => TermMetaFreqDataMatchType::Generic(match g {
                    yomichan_importer::dictionary_data::GenericFreqData::Object(obj) => GenericFreqData::Object(FreqObjectData { value: obj.value, display_value: obj.display_value }),
                    yomichan_importer::dictionary_data::GenericFreqData::Integer(i) => GenericFreqData::Integer(i),
                    yomichan_importer::dictionary_data::GenericFreqData::String(s) => GenericFreqData::String(s),
                }),
            },
            dictionary: f.dictionary,
        }),
        yomichan_importer::dictionary_database::DatabaseMetaMatchType::Pitch(p) => DatabaseMetaMatchType::Pitch(DatabaseMetaPitch {
            id: p.id, pitch_expression: p.pitch_expression, mode: match p.mode {
                yomichan_importer::dictionary_data::TermMetaModeType::Freq => TermMetaModeType::Freq,
                yomichan_importer::dictionary_data::TermMetaModeType::Pitch => TermMetaModeType::Pitch,
                yomichan_importer::dictionary_data::TermMetaModeType::Ipa => TermMetaModeType::Ipa,
            },
            data: TermMetaPitchData {
                reading: p.data.reading, pitches: p.data.pitches.into_iter().map(|p| DictionaryPitch {
                    position: p.position, nasal: p.nasal.map(|n| match n { VecNumOrNum::Vec(v) => VecNumOrNum::Vec(v), VecNumOrNum::Num(n) => VecNumOrNum::Num(n) }),
                    devoice: p.devoice.map(|d| match d { VecNumOrNum::Vec(v) => VecNumOrNum::Vec(v), VecNumOrNum::Num(n) => VecNumOrNum::Num(n) }),
                    tags: p.tags,
                }).collect(),
            },
            dictionary: p.dictionary,
        }),
        yomichan_importer::dictionary_database::DatabaseMetaMatchType::Phonetic(p) => DatabaseMetaMatchType::Phonetic(DatabaseMetaPhonetic {
            id: p.id, phonetic_expression: p.phonetic_expression, mode: match p.mode {
                yomichan_importer::dictionary_data::TermMetaModeType::Freq => TermMetaModeType::Freq,
                yomichan_importer::dictionary_data::TermMetaModeType::Pitch => TermMetaModeType::Pitch,
                yomichan_importer::dictionary_data::TermMetaModeType::Ipa => TermMetaModeType::Ipa,
            },
            data: TermMetaPhoneticData {
                reading: p.data.reading, transcriptions: p.data.transcriptions.into_iter().map(|t| PhoneticTranscription {
                    match_type: match t.match_type {
                        yomichan_importer::dictionary_database::TermPronunciationMatchType::PitchAccent => TermPronunciationMatchType::PitchAccent,
                        yomichan_importer::dictionary_database::TermPronunciationMatchType::PhoneticTranscription => TermPronunciationMatchType::PhoneticTranscription,
                    },
                    ipa: t.ipa, tags: t.tags.into_iter().map(|tag| DictionaryTag {
                        name: tag.name, category: tag.category, order: tag.order, score: tag.score, content: tag.content, dictionaries: tag.dictionaries, redundant: tag.redundant,
                    }).collect(),
                }).collect(),
            },
            dictionary: p.dictionary,
        }),
    }).collect();

    let dict_title_for_progress = dict_name.clone();

    let total_terms = external_data.term_list.len();
    tracing::info!("Inserting {} terms...", total_terms);

    {
        let conn_lock = db.conn.lock();
        let conn = conn_lock.unchecked_transaction()?;

        let mut inserted_count = 0;
        let mut last_pct_bucket = 0usize;
        for chunk in external_data.term_list.chunks(CHUNKS) {
            let serialized_chunk: Vec<SerializedTerm> = chunk
                .into_par_iter()
                .map(|t| {
                    let entry = DatabaseTermEntry {
                        id: t.0.clone(),
                        expression: t.1.clone(),
                        reading: t.2.clone(),
                        expression_reverse: t.3.clone(),
                        reading_reverse: t.4.clone(),
                        definition_tags: t.5.as_ref().map(|s| s.to_string()),
                        tags: t.6.as_ref().map(|s| s.to_string()),
                        rules: t.7.to_string(),
                        score: t.8,
                        glossary: t
                            .9
                            .iter()
                            .map(|g| match g {
                                yomichan_importer::structured_content::TermGlossaryGroupType::Content(c) => {
                                    TermGlossaryGroupType::Content(TermGlossaryContentGroup {
                                        html: c.html.clone(),
                                    })
                                }
                                yomichan_importer::structured_content::TermGlossaryGroupType::Deinflection(d) => {
                                    TermGlossaryGroupType::Deinflection(TermGlossaryDeinflection {
                                        form_of: d.form_of.clone(),
                                        rules: d.rules.iter().map(|s| s.to_owned()).collect(),
                                    })
                                }
                            })
                            .collect(),
                        sequence: t.10,
                        term_tags: t.11.as_ref().map(|s| s.to_string()),
                        dictionary: t.12.clone(),
                        file_path: t.13.clone(),
                    };
                    
                    let data_blob = encode(&entry).expect("Failed to encode");
                    SerializedTerm {
                        id: entry.id,
                        expression: entry.expression,
                        reading: entry.reading,
                        expression_reverse: entry.expression_reverse,
                        reading_reverse: entry.reading_reverse,
                        sequence: entry.sequence.map(|s| s as i64),
                        dictionary: entry.dictionary,
                        data: data_blob,
                    }
                })
                .collect();

            let mut sql = String::from("INSERT OR REPLACE INTO terms (id, expression, reading, expression_reverse, reading_reverse, sequence, dictionary, data) VALUES ");
            let placeholders: Vec<String> = (0..serialized_chunk.len())
                .map(|_| "(?, ?, ?, ?, ?, ?, ?, ?)".to_string())
                .collect();
            sql.push_str(&placeholders.join(", "));

            let mut params: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(serialized_chunk.len() * 8);
            for term in &serialized_chunk {
                params.push(&term.id);
                params.push(&term.expression);
                params.push(&term.reading);
                params.push(&term.expression_reverse);
                params.push(&term.reading_reverse);
                params.push(&term.sequence);
                params.push(&term.dictionary);
                params.push(&term.data);
            }

            conn.execute(&sql, rusqlite::params_from_iter(params))
                .expect("Batch insert failed");
            inserted_count += chunk.len();
            if total_terms > 0 {
                let bucket = (inserted_count * 25) / total_terms;
                if bucket > last_pct_bucket || inserted_count == total_terms {
                    last_pct_bucket = bucket;
                    let frac = 0.40 + 0.45 * (inserted_count as f32 / total_terms as f32);
                    on_step(
                        frac,
                        &dict_title_for_progress,
                        &format!("Writing terms ({inserted_count}/{total_terms})…"),
                    );
                }
            }
            if inserted_count % 100000 == 0 || inserted_count == total_terms {
                tracing::info!("Inserted {}/{} terms", inserted_count, total_terms);
            }
        }

        conn.commit().expect("Failed to commit");
        drop(conn_lock);
    }

    let summary = DictionarySummary {
        title: external_data.summary.title,
        revision: external_data.summary.revision,
        sequenced: external_data.summary.sequenced,
        minimum_yomitan_version: external_data.summary.minimum_yomitan_version,
        version: external_data.summary.version,
        import_date: external_data.summary.import_date,
        prefix_wildcards_supported: external_data.summary.prefix_wildcards_supported,
        counts: SummaryCounts {
            terms: SummaryItemCount {
                total: external_data.summary.counts.terms.total,
            },
            term_meta: SummaryMetaCount {
                total: external_data.summary.counts.term_meta.total,
                meta: MetaCounts {
                    freq: external_data.summary.counts.term_meta.meta.freq,
                    pitch: external_data.summary.counts.term_meta.meta.pitch,
                    ipa: external_data.summary.counts.term_meta.meta.ipa,
                },
            },
            kanji: SummaryItemCount {
                total: external_data.summary.counts.kanji.total,
            },
            kanji_meta: SummaryMetaCount {
                total: external_data.summary.counts.kanji_meta.total,
                meta: MetaCounts {
                    freq: external_data.summary.counts.kanji_meta.meta.freq,
                    pitch: external_data.summary.counts.kanji_meta.meta.pitch,
                    ipa: external_data.summary.counts.kanji_meta.meta.ipa,
                },
            },
            tag_meta: SummaryItemCount {
                total: external_data.summary.counts.tag_meta.total,
            },
            media: SummaryItemCount {
                total: external_data.summary.counts.media.total,
            },
        },
        styles: external_data.summary.styles,
    };

    let dictionary_options = DictionaryOptions {
        name: dict_name,
        alias: "".to_string(),
        enabled: true,
        allow_secondary_searches: true,
        definitions_collapsible: DictionaryDefinitionsCollapsible::default(),
        parts_of_speech_filter: true,
        use_deinflections: true,
        styles: None,
    };

    {
        let data_blob = encode(&summary).expect("Failed to encode summary");
        db.conn
            .lock()
            .execute(
                "INSERT OR REPLACE INTO summaries (title, data) VALUES (?, ?)",
                params![summary.title, data_blob],
            )
            .expect("Failed to insert summary");
    }

    tracing::info!("Inserting kanji, tags, and metas...");
    insert_kanji_batched(db.clone(), kanji_list)?;
    insert_tags_batched(db.clone(), tag_list)?;
    insert_kanji_meta_batched(db.clone(), kanji_meta_list)?;

    tracing::info!("Inserting term metas...");
    {
        let conn_lock = db.conn.lock();
        let conn = conn_lock
            .unchecked_transaction()
            .expect("Failed to start transaction");

        for chunk in term_meta_list.chunks(CHUNKS) {
            let mut sql = String::from(
                "INSERT OR REPLACE INTO term_meta (id, term, mode, dictionary, data) VALUES ",
            );
            let placeholders: Vec<String> = (0..chunk.len())
                .map(|_| "(?, ?, ?, ?, ?)".to_string())
                .collect();
            sql.push_str(&placeholders.join(", "));

            let mut params: Vec<&dyn rusqlite::ToSql> = Vec::new();
            let mut data = Vec::with_capacity(chunk.len());

            for item in chunk {
                match item {
                    DatabaseMetaMatchType::Frequency(freq) => {
                        let data_blob = encode(freq).unwrap();
                        data.push((
                            &freq.id,
                            &freq.freq_expression,
                            "freq",
                            &freq.dictionary,
                            data_blob,
                        ));
                    }
                    DatabaseMetaMatchType::Pitch(pitch) => {
                        let data_blob = encode(pitch).unwrap();
                        data.push((
                            &pitch.id,
                            &pitch.pitch_expression,
                            "pitch",
                            &pitch.dictionary,
                            data_blob,
                        ));
                    }
                    DatabaseMetaMatchType::Phonetic(ipa) => {
                        let data_blob = encode(ipa).unwrap();
                        data.push((
                            &ipa.id,
                            &ipa.phonetic_expression,
                            "ipa",
                            &ipa.dictionary,
                            data_blob,
                        ));
                    }
                }
            }

            for i in 0..chunk.len() {
                params.push(data[i].0);
                params.push(data[i].1);
                params.push(&data[i].2);
                params.push(data[i].3);
                params.push(&data[i].4);
            }

            conn.execute(&sql, rusqlite::params_from_iter(params))
                .expect("Batch insert failed");
        }
        conn.commit().expect("Failed to commit");
    }

    tracing::info!(
        "Import finished for dictionary: {}",
        dictionary_options.name
    );
    Ok((dictionary_options, total_terms))
}

fn insert_kanji_batched(
    db: Arc<DictionaryDatabase>,
    list: Vec<DatabaseKanjiEntry>,
) -> Result<(), rusqlite::Error> {
    let conn_lock = db.conn.lock();
    let conn = conn_lock.unchecked_transaction()?;
    for chunk in list.chunks(CHUNKS) {
        let mut sql =
            String::from("INSERT OR REPLACE INTO kanji (character, dictionary, data) VALUES ");
        let placeholders: Vec<String> = (0..chunk.len()).map(|_| "(?, ?, ?)".to_string()).collect();
        sql.push_str(&placeholders.join(", "));

        let mut params: Vec<&dyn rusqlite::ToSql> = Vec::new();
        let mut encoded_blobs = Vec::new();
        for item in chunk {
            encoded_blobs.push(encode(item).unwrap());
        }
        for (i, item) in chunk.iter().enumerate() {
            params.push(&item.character);
            params.push(&item.dictionary);
            params.push(&encoded_blobs[i]);
        }
        conn.execute(&sql, rusqlite::params_from_iter(params))?;
    }
    conn.commit()?;
    Ok(())
}

fn insert_tags_batched(
    db: Arc<DictionaryDatabase>,
    list: Vec<DatabaseTag>,
) -> Result<(), rusqlite::Error> {
    let conn_lock = db.conn.lock();
    let conn = conn_lock.unchecked_transaction()?;
    for chunk in list.chunks(CHUNKS) {
        let mut sql =
            String::from("INSERT OR REPLACE INTO tags (id, name, dictionary, data) VALUES ");
        let placeholders: Vec<String> = (0..chunk.len())
            .map(|_| "(?, ?, ?, ?)".to_string())
            .collect();
        sql.push_str(&placeholders.join(", "));

        let mut params: Vec<&dyn rusqlite::ToSql> = Vec::new();
        let mut encoded_blobs = Vec::new();
        for item in chunk {
            encoded_blobs.push(encode(item).unwrap());
        }
        for (i, item) in chunk.iter().enumerate() {
            params.push(&item.id);
            params.push(&item.name);
            params.push(&item.dictionary);
            params.push(&encoded_blobs[i]);
        }
        conn.execute(&sql, rusqlite::params_from_iter(params))?;
    }
    conn.commit()?;
    Ok(())
}

fn insert_kanji_meta_batched(
    db: Arc<DictionaryDatabase>,
    list: Vec<DatabaseMetaFrequency>,
) -> Result<(), rusqlite::Error> {
    let conn_lock = db.conn.lock();
    let conn = conn_lock.unchecked_transaction()?;
    for chunk in list.chunks(CHUNKS) {
        let mut sql =
            String::from("INSERT OR REPLACE INTO kanji_meta (character, dictionary, data) VALUES ");
        let placeholders: Vec<String> = (0..chunk.len()).map(|_| "(?, ?, ?)".to_string()).collect();
        sql.push_str(&placeholders.join(", "));

        let mut params: Vec<&dyn rusqlite::ToSql> = Vec::new();
        let mut encoded_blobs = Vec::new();
        for item in chunk {
            encoded_blobs.push(encode(item).unwrap());
        }
        for (i, item) in chunk.iter().enumerate() {
            params.push(&item.freq_expression);
            params.push(&item.dictionary);
            params.push(&encoded_blobs[i]);
        }
        conn.execute(&sql, rusqlite::params_from_iter(params))?;
    }
    conn.commit()?;
    Ok(())
}

// never used
// fn read_dir_helper<P: AsRef<Path>>(
//     path: P,
//     index: &mut PathBuf,
//     tag_banks: &mut Vec<PathBuf>,
//     kanji_meta_banks: &mut Vec<PathBuf>,
//     kanji_banks: &mut Vec<PathBuf>,
//     term_meta_banks: &mut Vec<PathBuf>,
//     term_banks: &mut Vec<PathBuf>,
// ) -> Result<(), io::Error> {
//     for entry in fs::read_dir(path)? {
//         let entry = entry?;
//         let path = entry.path();
//         if path.is_dir() {
//             read_dir_helper(
//                 &path,
//                 index,
//                 tag_banks,
//                 kanji_meta_banks,
//                 kanji_banks,
//                 term_meta_banks,
//                 term_banks,
//             )?;
//         } else {
//             let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
//             if file_name.contains("term_bank") {
//                 term_banks.push(path);
//             } else if file_name.contains("index.json") {
//                 *index = path;
//             } else if file_name.contains("term_meta_bank") {
//                 term_meta_banks.push(path);
//             } else if file_name.contains("kanji_meta_bank") {
//                 kanji_meta_banks.push(path);
//             } else if file_name.contains("kanji_bank") {
//                 kanji_banks.push(path);
//             } else if file_name.contains("tag_bank") {
//                 tag_banks.push(path);
//             }
//         }
//     }
//     Ok(())
// }
