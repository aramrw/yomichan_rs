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
use yomichan_importer::ImportBatch;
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

struct EncodedTermMeta {
    id: String,
    term: String,
    mode: &'static str,
    dictionary: String,
    data: Vec<u8>,
}

struct EncodedKanji {
    character: String,
    dictionary: Option<String>,
    data: Vec<u8>,
}

struct EncodedKanjiMeta {
    character: String,
    dictionary: String,
    data: Vec<u8>,
}

struct EncodedTag {
    id: String,
    name: String,
    dictionary: String,
    data: Vec<u8>,
}

enum EncodedBatch {
    Terms(Vec<SerializedTerm>),
    TermMeta(Vec<EncodedTermMeta>),
    Kanji(Vec<EncodedKanji>),
    KanjiMeta(Vec<EncodedKanjiMeta>),
    Tags(Vec<EncodedTag>),
}

#[inline]
fn map_mode(mode: yomichan_importer::dictionary_data::TermMetaModeType) -> TermMetaModeType {
    match mode {
        yomichan_importer::dictionary_data::TermMetaModeType::Freq => TermMetaModeType::Freq,
        yomichan_importer::dictionary_data::TermMetaModeType::Pitch => TermMetaModeType::Pitch,
        yomichan_importer::dictionary_data::TermMetaModeType::Ipa => TermMetaModeType::Ipa,
    }
}

#[inline]
fn map_generic_freq(
    g: yomichan_importer::dictionary_data::GenericFreqData,
) -> GenericFreqData {
    match g {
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
    }
}

#[inline]
fn map_freq_data(
    data: yomichan_importer::dictionary_data::TermMetaFreqDataMatchType,
) -> TermMetaFreqDataMatchType {
    match data {
        yomichan_importer::dictionary_data::TermMetaFreqDataMatchType::WithReading(wr) => {
            TermMetaFreqDataMatchType::WithReading(TermMetaFreqDataWithReading {
                reading: wr.reading,
                frequency: map_generic_freq(wr.frequency),
            })
        }
        yomichan_importer::dictionary_data::TermMetaFreqDataMatchType::Generic(g) => {
            TermMetaFreqDataMatchType::Generic(map_generic_freq(g))
        }
    }
}

fn encode_import_batch(batch: ImportBatch) -> Result<EncodedBatch, ImportError> {
    match batch {
        ImportBatch::Terms(terms) => {
            let mut out = Vec::with_capacity(terms.len());
            for t in terms {
                let entry = DatabaseTermEntry {
                    id: t.0,
                    expression: t.1,
                    reading: t.2,
                    expression_reverse: t.3,
                    reading_reverse: t.4,
                    definition_tags: t.5,
                    tags: t.6,
                    rules: t.7,
                    score: t.8,
                    glossary: t
                        .9
                        .into_iter()
                        .map(|g| match g {
                            yomichan_importer::structured_content::TermGlossaryGroupType::Content(c) => {
                                TermGlossaryGroupType::Content(TermGlossaryContentGroup {
                                    html: c.html,
                                })
                            }
                            yomichan_importer::structured_content::TermGlossaryGroupType::Deinflection(d) => {
                                TermGlossaryGroupType::Deinflection(TermGlossaryDeinflection {
                                    form_of: d.form_of,
                                    rules: d.rules,
                                })
                            }
                        })
                        .collect(),
                    sequence: t.10,
                    term_tags: t.11,
                    dictionary: t.12,
                    file_path: t.13,
                };
                let data_blob = encode(&entry)
                    .map_err(|e| ImportError::Custom(format!("Failed to encode term: {e}")))?;
                out.push(SerializedTerm {
                    id: entry.id,
                    expression: entry.expression,
                    reading: entry.reading,
                    expression_reverse: entry.expression_reverse,
                    reading_reverse: entry.reading_reverse,
                    sequence: entry.sequence.map(|s| s as i64),
                    dictionary: entry.dictionary,
                    data: data_blob,
                });
            }
            Ok(EncodedBatch::Terms(out))
        }
        ImportBatch::TermMeta(metas) => {
            let mut out = Vec::with_capacity(metas.len());
            for m in metas {
                match m {
                    yomichan_importer::dictionary_database::DatabaseMetaMatchType::Frequency(f) => {
                        let mapped = DatabaseMetaFrequency {
                            id: f.id,
                            freq_expression: f.freq_expression,
                            mode: map_mode(f.mode),
                            data: map_freq_data(f.data),
                            dictionary: f.dictionary,
                        };
                        let data_blob = encode(&mapped).map_err(|e| {
                            ImportError::Custom(format!("Failed to encode freq meta: {e}"))
                        })?;
                        out.push(EncodedTermMeta {
                            id: mapped.id,
                            term: mapped.freq_expression,
                            mode: "freq",
                            dictionary: mapped.dictionary,
                            data: data_blob,
                        });
                    }
                    yomichan_importer::dictionary_database::DatabaseMetaMatchType::Pitch(p) => {
                        let mapped = DatabaseMetaPitch {
                            id: p.id,
                            pitch_expression: p.pitch_expression,
                            mode: map_mode(p.mode),
                            data: TermMetaPitchData {
                                reading: p.data.reading,
                                pitches: p.data
                                    .pitches
                                    .into_iter()
                                    .map(|p| DictionaryPitch {
                                        position: p.position,
                                        nasal: p.nasal.map(|n| match n {
                                            VecNumOrNum::Vec(v) => VecNumOrNum::Vec(v),
                                            VecNumOrNum::Num(n) => VecNumOrNum::Num(n),
                                        }),
                                        devoice: p.devoice.map(|d| match d {
                                            VecNumOrNum::Vec(v) => VecNumOrNum::Vec(v),
                                            VecNumOrNum::Num(n) => VecNumOrNum::Num(n),
                                        }),
                                        tags: p.tags,
                                    })
                                    .collect(),
                            },
                            dictionary: p.dictionary,
                        };
                        let data_blob = encode(&mapped).map_err(|e| {
                            ImportError::Custom(format!("Failed to encode pitch meta: {e}"))
                        })?;
                        out.push(EncodedTermMeta {
                            id: mapped.id,
                            term: mapped.pitch_expression,
                            mode: "pitch",
                            dictionary: mapped.dictionary,
                            data: data_blob,
                        });
                    }
                    yomichan_importer::dictionary_database::DatabaseMetaMatchType::Phonetic(p) => {
                        let mapped = DatabaseMetaPhonetic {
                            id: p.id,
                            phonetic_expression: p.phonetic_expression,
                            mode: map_mode(p.mode),
                            data: TermMetaPhoneticData {
                                reading: p.data.reading,
                                transcriptions: p
                                    .data
                                    .transcriptions
                                    .into_iter()
                                    .map(|t| PhoneticTranscription {
                                        match_type: match t.match_type {
                                            yomichan_importer::dictionary_database::TermPronunciationMatchType::PitchAccent => {
                                                TermPronunciationMatchType::PitchAccent
                                            }
                                            yomichan_importer::dictionary_database::TermPronunciationMatchType::PhoneticTranscription => {
                                                TermPronunciationMatchType::PhoneticTranscription
                                            }
                                        },
                                        ipa: t.ipa,
                                        tags: t
                                            .tags
                                            .into_iter()
                                            .map(|tag| DictionaryTag {
                                                name: tag.name,
                                                category: tag.category,
                                                order: tag.order,
                                                score: tag.score,
                                                content: tag.content,
                                                dictionaries: tag.dictionaries,
                                                redundant: tag.redundant,
                                            })
                                            .collect(),
                                    })
                                    .collect(),
                            },
                            dictionary: p.dictionary,
                        };
                        let data_blob = encode(&mapped).map_err(|e| {
                            ImportError::Custom(format!("Failed to encode ipa meta: {e}"))
                        })?;
                        out.push(EncodedTermMeta {
                            id: mapped.id,
                            term: mapped.phonetic_expression,
                            mode: "ipa",
                            dictionary: mapped.dictionary,
                            data: data_blob,
                        });
                    }
                }
            }
            Ok(EncodedBatch::TermMeta(out))
        }
        ImportBatch::Kanji(kanji) => {
            let mut out = Vec::with_capacity(kanji.len());
            for k in kanji {
                let mapped = DatabaseKanjiEntry {
                    character: k.character,
                    onyomi: k.onyomi,
                    kunyomi: k.kunyomi,
                    tags: k.tags,
                    meanings: k.meanings,
                    stats: k.stats,
                    dictionary: k.dictionary,
                };
                let data_blob = encode(&mapped).map_err(|e| {
                    ImportError::Custom(format!("Failed to encode kanji entry: {e}"))
                })?;
                out.push(EncodedKanji {
                    character: mapped.character,
                    dictionary: mapped.dictionary,
                    data: data_blob,
                });
            }
            Ok(EncodedBatch::Kanji(out))
        }
        ImportBatch::KanjiMeta(metas) => {
            let mut out = Vec::with_capacity(metas.len());
            for m in metas {
                let mapped = DatabaseMetaFrequency {
                    id: m.id,
                    freq_expression: m.freq_expression,
                    mode: map_mode(m.mode),
                    data: map_freq_data(m.data),
                    dictionary: m.dictionary,
                };
                let data_blob = encode(&mapped).map_err(|e| {
                    ImportError::Custom(format!("Failed to encode kanji meta: {e}"))
                })?;
                out.push(EncodedKanjiMeta {
                    character: mapped.freq_expression,
                    dictionary: mapped.dictionary,
                    data: data_blob,
                });
            }
            Ok(EncodedBatch::KanjiMeta(out))
        }
        ImportBatch::Tags(tags) => {
            let mut out = Vec::with_capacity(tags.len());
            for t in tags {
                let mapped = DatabaseTag {
                    id: t.id,
                    name: t.name,
                    category: t.category,
                    order: t.order,
                    notes: t.notes,
                    score: t.score,
                    dictionary: t.dictionary,
                };
                let data_blob = encode(&mapped)
                    .map_err(|e| ImportError::Custom(format!("Failed to encode tag: {e}")))?;
                out.push(EncodedTag {
                    id: mapped.id,
                    name: mapped.name,
                    dictionary: mapped.dictionary,
                    data: data_blob,
                });
            }
            Ok(EncodedBatch::Tags(out))
        }
    }
}

fn import_dictionary_with_term_count_progress<P: AsRef<Path>>(
    zip_path: P,
    db: Arc<DictionaryDatabase>,
    _current_profile: Ptr<YomichanProfile>,
    file_label: &str,
    on_step: &dyn Fn(f32, &str, &str),
) -> Result<(DictionaryOptions, usize), ImportError> {
    let zip_path = zip_path.as_ref();
    on_step(0.05, file_label, "Parsing and writing archive…");

    let (tx, rx) = std::sync::mpsc::sync_channel::<EncodedBatch>(8);

    let (external_summary, total_terms) = std::thread::scope(
        |s| -> Result<(yomichan_importer::dictionary_importer::DictionarySummary, usize), ImportError> {
            let producer = s.spawn(move || {
                let tx = tx;
                let res = yomichan_importer::import_dictionary_streaming(zip_path, |batch| {
                    let encoded = encode_import_batch(batch).map_err(|e| {
                        yomichan_importer::errors::ImportError::Custom(e.to_string())
                    })?;
                    tx.send(encoded).map_err(|_| {
                        yomichan_importer::errors::ImportError::Custom(
                            "Database writer channel closed".to_string(),
                        )
                    })
                });
                drop(tx);
                res.map_err(|e| e.to_string())
            });

            let conn_lock = db.conn.lock();
            let tx_db = conn_lock.unchecked_transaction()?;

            let write_res: Result<usize, rusqlite::Error> = (|| {
                let mut stmt_terms = tx_db.prepare_cached(
                    "INSERT OR REPLACE INTO terms (id, expression, reading, expression_reverse, reading_reverse, sequence, dictionary, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                )?;
                let mut stmt_term_meta = tx_db.prepare_cached(
                    "INSERT OR REPLACE INTO term_meta (id, term, mode, dictionary, data) VALUES (?1, ?2, ?3, ?4, ?5)",
                )?;
                let mut stmt_kanji = tx_db.prepare_cached(
                    "INSERT OR REPLACE INTO kanji (character, dictionary, data) VALUES (?1, ?2, ?3)",
                )?;
                let mut stmt_kanji_meta = tx_db.prepare_cached(
                    "INSERT OR REPLACE INTO kanji_meta (character, dictionary, data) VALUES (?1, ?2, ?3)",
                )?;
                let mut stmt_tags = tx_db.prepare_cached(
                    "INSERT OR REPLACE INTO tags (id, name, dictionary, data) VALUES (?1, ?2, ?3, ?4)",
                )?;

                let mut inserted_terms = 0usize;
                let mut batches_done = 0usize;
                while let Ok(batch) = rx.recv() {
                    match batch {
                        EncodedBatch::Terms(rows) => {
                            for term in rows {
                                stmt_terms.execute(params![
                                    term.id,
                                    term.expression,
                                    term.reading,
                                    term.expression_reverse,
                                    term.reading_reverse,
                                    term.sequence,
                                    term.dictionary,
                                    term.data,
                                ])?;
                                inserted_terms += 1;
                            }
                            batches_done += 1;
                            let frac = 0.15 + 0.75 * (1.0 - 1.0 / (1.0 + batches_done as f32 * 0.08));
                            on_step(
                                frac,
                                file_label,
                                &format!("Writing terms ({inserted_terms})…"),
                            );
                        }
                        EncodedBatch::TermMeta(rows) => {
                            for meta in rows {
                                stmt_term_meta.execute(params![
                                    meta.id,
                                    meta.term,
                                    meta.mode,
                                    meta.dictionary,
                                    meta.data,
                                ])?;
                            }
                        }
                        EncodedBatch::Kanji(rows) => {
                            for k in rows {
                                stmt_kanji.execute(params![k.character, k.dictionary, k.data])?;
                            }
                        }
                        EncodedBatch::KanjiMeta(rows) => {
                            for km in rows {
                                stmt_kanji_meta
                                    .execute(params![km.character, km.dictionary, km.data])?;
                            }
                        }
                        EncodedBatch::Tags(rows) => {
                            for tag in rows {
                                stmt_tags.execute(params![
                                    tag.id,
                                    tag.name,
                                    tag.dictionary,
                                    tag.data,
                                ])?;
                            }
                        }
                    }
                }
                Ok(inserted_terms)
            })();

            // Always drop rx before joining producer so any blocked tx.send wakes up on error.
            drop(rx);

            let producer_res = producer
                .join()
                .map_err(|_| ImportError::Custom("Importer worker thread panicked".to_string()))?;

            let inserted_terms = write_res?;
            let external_summary = producer_res.map_err(ImportError::ExternalImporter)?;

            let summary = DictionarySummary {
                title: external_summary.title.clone(),
                revision: external_summary.revision.clone(),
                sequenced: external_summary.sequenced,
                minimum_yomitan_version: external_summary.minimum_yomitan_version.clone(),
                version: external_summary.version,
                import_date: external_summary.import_date,
                prefix_wildcards_supported: external_summary.prefix_wildcards_supported,
                counts: SummaryCounts {
                    terms: SummaryItemCount {
                        total: external_summary.counts.terms.total,
                    },
                    term_meta: SummaryMetaCount {
                        total: external_summary.counts.term_meta.total,
                        meta: MetaCounts {
                            freq: external_summary.counts.term_meta.meta.freq,
                            pitch: external_summary.counts.term_meta.meta.pitch,
                            ipa: external_summary.counts.term_meta.meta.ipa,
                        },
                    },
                    kanji: SummaryItemCount {
                        total: external_summary.counts.kanji.total,
                    },
                    kanji_meta: SummaryMetaCount {
                        total: external_summary.counts.kanji_meta.total,
                        meta: MetaCounts {
                            freq: external_summary.counts.kanji_meta.meta.freq,
                            pitch: external_summary.counts.kanji_meta.meta.pitch,
                            ipa: external_summary.counts.kanji_meta.meta.ipa,
                        },
                    },
                    tag_meta: SummaryItemCount {
                        total: external_summary.counts.tag_meta.total,
                    },
                    media: SummaryItemCount {
                        total: external_summary.counts.media.total,
                    },
                },
                styles: external_summary.styles.clone(),
            };

            let summary_blob = encode(&summary)
                .map_err(|e| ImportError::Custom(format!("Failed to encode summary: {e}")))?;
            tx_db.execute(
                "INSERT OR REPLACE INTO summaries (title, data) VALUES (?1, ?2)",
                params![&summary.title, &summary_blob],
            )?;
            tx_db.commit()?;

            Ok((external_summary, inserted_terms))
        },
    )?;

    let dict_name = external_summary.title;
    on_step(0.95, &dict_name, "Dictionary import complete");
    tracing::info!(
        "Import finished for dictionary: {} ({} terms)",
        dict_name,
        total_terms
    );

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

    Ok((dictionary_options, total_terms))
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
