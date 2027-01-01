use crate::database::dictionary_importer::DictionarySummary;
use crate::dictionary_importer::CHUNKS;
use crate::translator::core::TagTargetItem;
use yomichanrs_importer::dictionary_data::{TermMetaFreqDataMatchType, TermMetaModeType, TermMetaPitchData};
use yomichanrs_importer::dictionary_database::{TermEntry, TermMetaPhoneticData};
use yomichanrs_importer::dictionary_database::{TermSourceMatchSource, TermSourceMatchType};
use yomichanrs_importer::structured_content::{TermGlossaryDeinflection, TermGlossaryGroupType};
use serde_with::{serde_as, NoneAsEmptyString};

use indexmap::{IndexMap, IndexSet};
use native_model::{decode, native_model};
use parking_lot::Mutex;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::sync::Arc;

use log;
use serde::{Deserialize, Serialize};

use std::hash::BuildHasher;
use std::path::Path;

use crate::{FastHashMap, FastHashSet};
use rapidhash::HashMapExt;

pub trait DictionarySet: Sync + Send {
    fn has(&self, value: &str) -> bool;
}

impl<S: BuildHasher + Send + Sync> DictionarySet for IndexSet<String, S> {
    fn has(&self, value: &str) -> bool {
        self.contains(value)
    }
}
impl<S: BuildHasher + Send + Sync> DictionarySet for &IndexSet<String, S> {
    fn has(&self, value: &str) -> bool {
        self.contains(value)
    }
}
impl<V: Send + Sync, S: BuildHasher + Send + Sync> DictionarySet for IndexMap<String, V, S> {
    fn has(&self, value: &str) -> bool {
        self.contains_key(value)
    }
}
impl<V: Send + Sync, S: BuildHasher + Send + Sync> DictionarySet for &IndexMap<String, V, S> {
    fn has(&self, value: &str) -> bool {
        self.contains_key(value)
    }
}

pub type MediaDataArrayBufferContent = MediaDataBase<Vec<u8>>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaDataBase<TContentType: Serialize> {
    dictionary: String,
    path: String,
    media_type: String,
    width: u16,
    height: u16,
    content: TContentType,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum MediaType {
    ArrayBuffer(Vec<u8>),
    String(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DatabaseTermMeta {
    pub index: usize,
    pub term: String,
    pub mode: TermMetaModeType,
    pub data: DatabaseMetaMatchType,
    pub dictionary: String,
}

impl From<DatabaseTermEntryTuple> for DatabaseTermEntry {
    fn from(tuple: DatabaseTermEntryTuple) -> Self {
        Self {
            id: tuple.0,
            expression: tuple.1,
            reading: tuple.2,
            expression_reverse: tuple.3,
            reading_reverse: tuple.4,
            definition_tags: tuple.5,
            tags: tuple.6,
            rules: tuple.7,
            score: tuple.8,
            glossary: tuple.9,
            sequence: tuple.10,
            term_tags: tuple.11,
            dictionary: tuple.12,
            file_path: tuple.13,
        }
    }
}

// WARNING: Never use `#[skip_serializing_none]` or similar serde macros that omit fields from serialization on this struct.
// `postcard` is a strict, positional binary format. Omitting a field (like `None`) from the byte stream breaks positional
// deserialization and causes issues like "Found an Option discriminant that wasn't 0 or 1" or "Hit the end of buffer".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[native_model(id = 2, version = 1, with = native_model::postcard_1_0::PostCard)]
pub struct DatabaseTermEntry {
    pub id: String,
    pub expression: String,
    pub reading: String,
    pub expression_reverse: String,
    pub reading_reverse: String,
    pub definition_tags: Option<String>,
    pub tags: Option<String>,
    pub rules: String,
    pub score: i128,
    pub glossary: Vec<TermGlossaryGroupType>,
    pub sequence: Option<i128>,
    pub term_tags: Option<String>,
    pub dictionary: String,
    pub file_path: String,
}

#[derive(Serialize, Deserialize)]
pub struct DatabaseTermEntryTuple(
    pub String,                     // id
    pub String,                     // expression
    pub String,                     // reading
    pub String,                     // expression_reverse
    pub String,                     // reading_reverse
    pub Option<String>,             // definition_tags
    pub Option<String>,             // tags
    pub String,                     // rules
    pub i128,                       // score
    pub Vec<TermGlossaryGroupType>, // glossary
    pub Option<i128>,               // sequence
    pub Option<String>,             // term_tags
    pub String,                     // dictionary
    pub String,                     // file_path
);

impl DatabaseTermEntry {
    pub fn into_term_generic(
        self,
        match_type: &mut TermSourceMatchType,
        data: FindMulitBulkData,
    ) -> TermEntry {
        let match_source_is_term = data.index_index == 0;
        let match_source = match match_source_is_term {
            true => TermSourceMatchSource::Term,
            false => TermSourceMatchSource::Reading,
        };
        let found = match match_source {
            TermSourceMatchSource::Term => self.expression == data.item,
            TermSourceMatchSource::Reading => self.reading == data.item,
            _ => unreachable!(),
        };
        if found {
            *match_type = TermSourceMatchType::Exact;
        }
        self.into_term_entry_specific(match_source, *match_type, data.item_index)
    }
    pub fn into_term_entry_specific(
        self,
        match_source: TermSourceMatchSource,
        match_type: TermSourceMatchType,
        index: usize,
    ) -> TermEntry {
        let DatabaseTermEntry {
            id,
            expression,
            reading,
            definition_tags,
            rules,
            score,
            glossary,
            sequence,
            term_tags,
            dictionary,
            ..
        } = self;
        TermEntry {
            id,
            index,
            match_type,
            match_source,
            term: expression,
            reading,
            definition_tags: split_optional_string_field(definition_tags),
            term_tags: split_optional_string_field(term_tags),
            rules: split_optional_string_field(Some(rules)),
            definitions: glossary,
            score,
            dictionary,
            sequence: sequence.unwrap_or(-1),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[native_model(id = 9, version = 1, with = native_model::postcard_1_0::PostCard)]
pub struct DatabaseTag {
    pub id: String,
    pub name: String,
    pub category: String,
    pub order: i64,
    pub notes: String,
    pub score: i128,
    pub dictionary: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum DatabaseMetaMatchType {
    Frequency(DatabaseMetaFrequency),
    Pitch(DatabaseMetaPitch),
    Phonetic(DatabaseMetaPhonetic),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[native_model(id = 3, version = 1, with = native_model::postcard_1_0::PostCard)]
pub struct DatabaseMetaFrequency {
    pub id: String,
    pub freq_expression: String,
    pub mode: TermMetaModeType,
    pub data: TermMetaFreqDataMatchType,
    pub dictionary: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[native_model(id = 4, version = 1, with = native_model::postcard_1_0::PostCard)]
pub struct DatabaseMetaPitch {
    pub id: String,
    pub pitch_expression: String,
    pub mode: TermMetaModeType,
    pub data: TermMetaPitchData,
    pub dictionary: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[native_model(id = 5, version = 1, with = native_model::postcard_1_0::PostCard)]
pub struct DatabaseMetaPhonetic {
    pub id: String,
    pub phonetic_expression: String,
    pub mode: TermMetaModeType,
    pub data: TermMetaPhoneticData,
    pub dictionary: String,
}

#[native_model(id = 8, version = 1, with = native_model::postcard_1_0::PostCard)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DatabaseKanjiMeta {
    pub character: String,
    pub mode: TermMetaModeType,
    pub data: TermMetaFreqDataMatchType,
    pub dictionary: String,
}

#[native_model(id = 7, version = 1, with = native_model::postcard_1_0::PostCard)]
#[serde_as]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseKanjiEntry {
    pub character: String,
    #[serde_as(as = "NoneAsEmptyString")]
    pub onyomi: Option<String>,
    #[serde_as(as = "NoneAsEmptyString")]
    pub kunyomi: Option<String>,
    #[serde_as(as = "NoneAsEmptyString")]
    pub tags: Option<String>,
    pub meanings: Vec<String>,
    pub stats: Option<IndexMap<String, String>>,
    pub dictionary: Option<String>,
}

#[derive(thiserror::Error, Debug)]
#[error("queries returned None:\n {queries:#?}\n reason: {reason}")]
pub struct QueryRequestError {
    queries: Vec<QueryRequestMatchType>,
    reason: Box<rusqlite::Error>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum QueryRequestMatchType {
    TermExactQueryRequest(TermExactQueryRequest),
    GenericQueryRequest(GenericQueryRequest),
}

#[derive(thiserror::Error, Debug)]
pub enum DictionaryDatabaseError {
    #[error("database error: {0}")]
    Database(#[from] Box<rusqlite::Error>),
    #[error("failed to find terms: {0}")]
    QueryRequest(#[from] QueryRequestError),
    #[error("incorrect variant(s) passed: {wrong:#?}\nexpected: {expected:#?}")]
    WrongQueryRequestMatchType {
        wrong: QueryRequestMatchType,
        expected: QueryRequestMatchType,
    },
}

impl From<rusqlite::Error> for DictionaryDatabaseError {
    fn from(e: rusqlite::Error) -> Self {
        DictionaryDatabaseError::Database(Box::new(e))
    }
}

// Ensure row conversion methods handle errors correctly by converting to DictionaryDatabaseError
impl From<rusqlite::Error> for Box<DictionaryDatabaseError> {
    fn from(e: rusqlite::Error) -> Self {
        Box::new(DictionaryDatabaseError::Database(Box::new(e)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TermExactQueryRequest {
    pub term: String,
    pub reading: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Eq, PartialOrd, Ord, Hash)]
pub enum QueryType {
    String(String),
    Sequence(i128),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Eq, PartialOrd, Ord, Hash)]
pub struct GenericQueryRequest {
    pub query_type: QueryType,
    pub dictionary: String,
}
impl From<&TagTargetItem> for GenericQueryRequest {
    fn from(value: &TagTargetItem) -> Self {
        Self {
            query_type: QueryType::String(value.query.clone()),
            dictionary: value.dictionary.clone(),
        }
    }
}
impl From<TagTargetItem> for GenericQueryRequest {
    fn from(value: TagTargetItem) -> Self {
        Self {
            query_type: QueryType::String(value.query),
            dictionary: value.dictionary,
        }
    }
}
impl GenericQueryRequest {
    pub fn new(query_type: QueryType, dictionary: &str) -> Self {
        Self {
            query_type,
            dictionary: dictionary.to_string(),
        }
    }
    pub fn from_query_type_slice_to_vec(queries: &[QueryType], dictionary: &str) -> Vec<Self> {
        queries
            .iter()
            .map(|q| Self::new(q.clone(), dictionary))
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum FindMultiBulkDataItemType {
    String(String),
}
impl PartialEq<FindMultiBulkDataItemType> for String {
    fn eq(&self, other: &FindMultiBulkDataItemType) -> bool {
        match other {
            FindMultiBulkDataItemType::String(s_other) => self == s_other,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FindMulitBulkData {
    pub item: FindMultiBulkDataItemType,
    pub item_index: usize,
    pub index_index: usize,
}

pub struct DictionaryDatabase {
    pub conn: Arc<Mutex<Connection>>,
}

impl DictionaryDatabase {
    /// Opens an existing SQLite dictionary database or creates a new one at `path`,
    /// returning an error instead of panicking or deleting an existing file on failure.
    pub fn try_new(path: impl AsRef<Path>) -> Result<Self, Box<DictionaryDatabaseError>> {
        let conn = Connection::open(path.as_ref())?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 5000;
            PRAGMA cache_size = -32000;
            PRAGMA temp_store = MEMORY;
        ",
        )?;

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.setup_tables()?;
        Ok(db)
    }

    pub fn new(path: impl AsRef<Path>) -> Self {
        Self::try_new(path).expect("Failed to open or initialize SQLite database")
    }

    /// Opens an existing SQLite dictionary database strictly read-only without running
    /// schema creation or changing journal mode, allowing safe concurrent reads alongside
    /// a running `yomichan-app` instance.
    pub fn try_open_read_only(path: impl AsRef<Path>) -> Result<Self, Box<DictionaryDatabaseError>> {
        let conn = Connection::open_with_flags(
            path.as_ref(),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    fn setup_tables(&self) -> Result<(), rusqlite::Error> {
        self.conn.lock().execute_batch(
            "
            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value BLOB
            );
            CREATE TABLE IF NOT EXISTS summaries (
                title TEXT PRIMARY KEY,
                data BLOB
            );
            CREATE TABLE IF NOT EXISTS terms (
                id TEXT PRIMARY KEY,
                expression TEXT,
                reading TEXT,
                expression_reverse TEXT,
                reading_reverse TEXT,
                sequence INTEGER,
                dictionary TEXT,
                data BLOB
            );
            CREATE INDEX IF NOT EXISTS idx_terms_expression ON terms(expression);
            CREATE INDEX IF NOT EXISTS idx_terms_reading ON terms(reading);
            CREATE INDEX IF NOT EXISTS idx_terms_expression_reverse ON terms(expression_reverse);
            CREATE INDEX IF NOT EXISTS idx_terms_reading_reverse ON terms(reading_reverse);
            CREATE INDEX IF NOT EXISTS idx_terms_dictionary ON terms(dictionary);
            CREATE INDEX IF NOT EXISTS idx_terms_sequence_dictionary ON terms(sequence, dictionary);

            CREATE TABLE IF NOT EXISTS term_meta (
                id TEXT PRIMARY KEY,
                term TEXT,
                mode TEXT,
                dictionary TEXT,
                data BLOB
            );
            CREATE INDEX IF NOT EXISTS idx_term_meta_term ON term_meta(term);
            CREATE INDEX IF NOT EXISTS idx_term_meta_dictionary ON term_meta(dictionary);

            CREATE TABLE IF NOT EXISTS kanji (
                character TEXT PRIMARY KEY,
                dictionary TEXT,
                data BLOB
            );
            CREATE TABLE IF NOT EXISTS kanji_meta (
                character TEXT PRIMARY KEY,
                dictionary TEXT,
                data BLOB
            );
            CREATE TABLE IF NOT EXISTS tags (
                id TEXT PRIMARY KEY,
                name TEXT,
                dictionary TEXT,
                data BLOB
            );
            CREATE INDEX IF NOT EXISTS idx_tags_name ON tags(name);
            CREATE INDEX IF NOT EXISTS idx_tags_name_dictionary ON tags(name, dictionary);
        ",
        )
    }

    pub fn begin_import_session(&self) -> Result<(), rusqlite::Error> {
        let conn = self.conn.lock();
        conn.execute_batch(
            "
            PRAGMA synchronous = OFF;
            PRAGMA temp_store = MEMORY;
            PRAGMA cache_size = -200000;
            PRAGMA mmap_size = 268435456;
        ",
        )?;

        let terms_empty = conn
            .query_row("SELECT 1 FROM terms LIMIT 1", [], |_| Ok(()))
            .optional()?
            .is_none();
        if terms_empty {
            conn.execute_batch(
                "
                DROP INDEX IF EXISTS idx_terms_expression;
                DROP INDEX IF EXISTS idx_terms_reading;
                DROP INDEX IF EXISTS idx_terms_expression_reverse;
                DROP INDEX IF EXISTS idx_terms_reading_reverse;
                DROP INDEX IF EXISTS idx_terms_dictionary;
                DROP INDEX IF EXISTS idx_terms_sequence_dictionary;
            ",
            )?;
        }

        let term_meta_empty = conn
            .query_row("SELECT 1 FROM term_meta LIMIT 1", [], |_| Ok(()))
            .optional()?
            .is_none();
        if term_meta_empty {
            conn.execute_batch(
                "
                DROP INDEX IF EXISTS idx_term_meta_term;
                DROP INDEX IF EXISTS idx_term_meta_dictionary;
            ",
            )?;
        }

        Ok(())
    }

    pub fn end_import_session(&self) -> Result<(), rusqlite::Error> {
        let conn = self.conn.lock();
        conn.execute_batch(
            "
            CREATE INDEX IF NOT EXISTS idx_terms_expression ON terms(expression);
            CREATE INDEX IF NOT EXISTS idx_terms_reading ON terms(reading);
            CREATE INDEX IF NOT EXISTS idx_terms_expression_reverse ON terms(expression_reverse);
            CREATE INDEX IF NOT EXISTS idx_terms_reading_reverse ON terms(reading_reverse);
            CREATE INDEX IF NOT EXISTS idx_terms_dictionary ON terms(dictionary);
            CREATE INDEX IF NOT EXISTS idx_terms_sequence_dictionary ON terms(sequence, dictionary);

            CREATE INDEX IF NOT EXISTS idx_term_meta_term ON term_meta(term);
            CREATE INDEX IF NOT EXISTS idx_term_meta_dictionary ON term_meta(dictionary);

            PRAGMA synchronous = NORMAL;
            PRAGMA temp_store = MEMORY;
            PRAGMA cache_size = -32000;
            PRAGMA wal_checkpoint(TRUNCATE);
        ",
        )
    }

    pub fn get_dictionary_count(&self) -> Result<usize, Box<DictionaryDatabaseError>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached("SELECT COUNT(*) FROM summaries")?;
        let count: i64 = stmt.query_row([], |row| row.get(0))?;
        Ok(count.max(0) as usize)
    }

    pub fn get_dictionary_summaries(
        &self,
    ) -> Result<Vec<DictionarySummary>, Box<DictionaryDatabaseError>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare("SELECT data FROM summaries")?;
        let summaries = stmt
            .query_map([], |row| {
                let data: Vec<u8> = row.get(0)?;
                decode::<DictionarySummary>(data)
                    .map(|(t, _)| t)
                    .map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            0,
                            rusqlite::types::Type::Blob,
                            Box::new(e),
                        )
                    })
            })?
            .collect::<Result<Vec<_>, rusqlite::Error>>()?;

        let mut summaries = summaries;
        summaries.sort_by_key(|s| s.import_date);
        Ok(summaries)
    }

    pub fn get_settings(&self) -> Result<Option<Vec<u8>>, Box<DictionaryDatabaseError>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare("SELECT value FROM settings WHERE key = 'options'")?;
        let mut rows = stmt.query_map([], |row| row.get(0))?;
        if let Some(row) = rows.next() {
            Ok(Some(row?))
        } else {
            Ok(None)
        }
    }

    pub fn set_settings(&self, blob: &[u8]) -> Result<(), Box<DictionaryDatabaseError>> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('options', ?)",
            [blob],
        )?;
        Ok(())
    }

    pub fn remove_dictionary_by_name(
        &self,
        name: &str,
    ) -> Result<(), Box<DictionaryDatabaseError>> {
        log::info!("Database: Removing dictionary '{}'...", name);
        let conn = self.conn.lock();
        conn.execute("DELETE FROM summaries WHERE title = ?", [name])?;
        conn.execute("DELETE FROM terms WHERE dictionary = ?", [name])?;
        conn.execute("DELETE FROM term_meta WHERE dictionary = ?", [name])?;
        conn.execute("DELETE FROM kanji WHERE dictionary = ?", [name])?;
        conn.execute("DELETE FROM kanji_meta WHERE dictionary = ?", [name])?;
        conn.execute("DELETE FROM tags WHERE dictionary = ?", [name])?;
        Ok(())
    }

    /// Returns the number of frequency metadata rows per dictionary (used as max-rank scale for normalization).
    pub fn frequency_dictionary_stats(
        &self,
    ) -> Result<IndexMap<String, u32>, Box<DictionaryDatabaseError>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT dictionary, COUNT(*) FROM term_meta WHERE mode = 'freq' GROUP BY dictionary",
        )?;
        let rows = stmt.query_map([], |row| {
            let dict: String = row.get(0)?;
            let count: i64 = row.get(1)?;
            Ok((dict, count.max(0) as u32))
        })?;
        let mut stats = IndexMap::new();
        for row in rows {
            let (dict, count) = row?;
            stats.insert(dict, count);
        }
        Ok(stats)
    }

    pub fn find_terms_bulk(
        &self,
        term_list_input: &[impl AsRef<str>],
        dictionaries: &dyn DictionarySet,
        match_type: TermSourceMatchType,
    ) -> Result<Vec<TermEntry>, Box<DictionaryDatabaseError>> {
        let term_list_refs: Vec<&str> = term_list_input.iter().map(|s| s.as_ref()).collect();
        let (processed_term_list, actual_column) = match match_type {
            TermSourceMatchType::Suffix => (
                term_list_refs
                    .iter()
                    .map(|s| s.chars().rev().collect::<String>())
                    .collect::<Vec<String>>(),
                "expression_reverse",
            ),
            _ => (
                term_list_refs.iter().map(|s| s.to_string()).collect(),
                "expression",
            ),
        };
        let actual_reading_column = if match_type == TermSourceMatchType::Suffix {
            "reading_reverse"
        } else {
            "reading"
        };
        let mut all_final_results: Vec<TermEntry> = Vec::new();
        let mut visited_ids: FastHashSet<String> = FastHashSet::default();
        if processed_term_list.is_empty() {
            return Ok(all_final_results);
        }
        let conn = self.conn.lock();
        for chunk in processed_term_list.chunks(CHUNKS) {
            let mut chunk_index: FastHashMap<&str, usize> = FastHashMap::with_capacity(chunk.len());
            for (idx, item) in chunk.iter().enumerate() {
                chunk_index.entry(item.as_str()).or_insert(idx);
            }

            let placeholders: String = chunk.iter().map(|_| "?").collect::<Vec<_>>().join(",");
            let query = format!(
                "SELECT dictionary, expression, reading, data FROM terms WHERE ({} IN ({}) OR {} IN ({}))",
                actual_column, placeholders, actual_reading_column, placeholders
            );
            let mut stmt = conn.prepare_cached(&query)?;
            let mut params_vec: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() * 2);
            for term in chunk {
                params_vec.push(term);
            }
            for term in chunk {
                params_vec.push(term);
            }
            let rows = stmt.query_map(rusqlite::params_from_iter(params_vec), |row| {
                let dict_str = row.get_ref(0)?.as_str()?;
                if !dictionaries.has(dict_str) {
                    return Ok(None);
                }
                let expression: String = row.get(1)?;
                let reading: String = row.get(2)?;
                let data: Vec<u8> = row.get(3)?;
                let data_len = data.len();
                let (db_model, _) = decode::<DatabaseTermEntry>(data).map_err(|e| {
                    log::debug!(
                        "Failed to decode expression: {}, reading: {}, data len: {}",
                        expression,
                        reading,
                        data_len
                    );
                    rusqlite::Error::FromSqlConversionFailure(
                        3,
                        rusqlite::types::Type::Blob,
                        Box::new(e),
                    )
                })?;
                Ok(Some((db_model, expression, reading)))
            })?;
            for row_result in rows {
                let Some((db_model, expression, reading)) = row_result? else {
                    continue;
                };

                let matched: Option<(usize, String, usize)> = match match_type {
                    TermSourceMatchType::Exact => {
                        let expr_hit = chunk_index.get(expression.as_str()).copied();
                        let read_hit = chunk_index.get(reading.as_str()).copied();
                        match (expr_hit, read_hit) {
                            (Some(ei), Some(ri)) if ei <= ri => Some((ei, expression, 0)),
                            (Some(_), Some(ri)) => {
                                let kind = if expression == reading { 0 } else { 1 };
                                Some((ri, reading, kind))
                            }
                            (Some(ei), None) => Some((ei, expression, 0)),
                            (None, Some(ri)) => Some((ri, reading, 1)),
                            (None, None) => None,
                        }
                    }
                    TermSourceMatchType::Suffix => {
                        let rev_expr: String = expression.chars().rev().collect();
                        let rev_read: String = reading.chars().rev().collect();
                        let expr_hit = chunk_index.get(rev_expr.as_str()).copied();
                        let read_hit = chunk_index.get(rev_read.as_str()).copied();
                        match (expr_hit, read_hit) {
                            (Some(ei), Some(ri)) if ei <= ri => Some((ei, rev_expr, 0)),
                            (Some(_), Some(ri)) => {
                                let kind = if rev_expr == rev_read { 0 } else { 1 };
                                Some((ri, rev_read, kind))
                            }
                            (Some(ei), None) => Some((ei, rev_expr, 0)),
                            (None, Some(ri)) => Some((ri, rev_read, 1)),
                            (None, None) => None,
                        }
                    }
                    _ => {
                        let mut found = None;
                        for (item_idx, item_to_query) in chunk.iter().enumerate() {
                            if expression.starts_with(item_to_query)
                                || reading.starts_with(item_to_query)
                            {
                                let index_kind_idx = if expression.contains(item_to_query) {
                                    0
                                } else {
                                    1
                                };
                                found = Some((item_idx, item_to_query.clone(), index_kind_idx));
                                break;
                            }
                        }
                        found
                    }
                };

                if let Some((item_idx, matched_item, index_kind_idx)) = matched {
                    let mut current_match_type_for_result = match_type;
                    let find_data = FindMulitBulkData {
                        item: FindMultiBulkDataItemType::String(matched_item),
                        item_index: item_idx,
                        index_index: index_kind_idx,
                    };
                    let term_entry =
                        db_model.into_term_generic(&mut current_match_type_for_result, find_data);
                    if visited_ids.insert(term_entry.id.clone()) {
                        all_final_results.push(term_entry);
                    }
                }
            }
        }
        Ok(all_final_results)
    }

    /// Queries `terms` by exact `expression` and returns deduplicated dictionary `non-lemma`
    /// deinflection redirects as `(form_of, rules)` pairs.
    ///
    /// When `allowed_dictionaries` is `Some(set)`, rows from other dictionaries are skipped
    /// before decoding their BLOB payloads.
    pub fn find_deinflection_forms(
        &self,
        expression: &str,
        allowed_dictionaries: Option<&std::collections::HashSet<String>>,
    ) -> Result<Vec<(String, Vec<String>)>, Box<DictionaryDatabaseError>> {
        let conn = self.conn.lock();
        let mut stmt =
            conn.prepare_cached("SELECT dictionary, data FROM terms WHERE expression = ?")?;
        let mut seen = std::collections::HashSet::new();
        let mut results = Vec::new();
        let rows = stmt.query_map([expression], |row| {
            let dict_str = row.get_ref(0)?.as_str()?;
            if let Some(allowed) = allowed_dictionaries {
                if !allowed.contains(dict_str) {
                    return Ok(None);
                }
            }
            let data: Vec<u8> = row.get(1)?;
            decode::<DatabaseTermEntry>(data)
                .map(|(entry, _)| Some(entry))
                .map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        1,
                        rusqlite::types::Type::Blob,
                        Box::new(e),
                    )
                })
        })?;
        for row in rows {
            let Some(entry) = row? else {
                continue;
            };
            for def in entry.glossary {
                if let TermGlossaryGroupType::Deinflection(TermGlossaryDeinflection {
                    form_of,
                    rules,
                }) = def
                {
                    let form_of_str = form_of.to_string();
                    let rules_vec: Vec<String> = rules.into_iter().map(|r| r.to_string()).collect();
                    if !form_of_str.is_empty() && seen.insert((form_of_str.clone(), rules_vec.clone())) {
                        results.push((form_of_str, rules_vec));
                    }
                }
            }
        }
        Ok(results)
    }

    /// Resolves enabled dictionaries with `use_deinflections = true` across all stored profiles
    /// whose configured language matches `lang` (case-insensitively).
    ///
    /// Returns `Ok(None)` when no settings blob is stored or no matching profile enables any
    /// deinflection dictionaries, allowing callers to fall back to searching all dictionaries.
    pub fn deinflection_dictionaries_for_language(
        &self,
        lang: &str,
    ) -> Result<Option<std::collections::HashSet<String>>, Box<DictionaryDatabaseError>> {
        let Some(blob) = self.get_settings()? else {
            return Ok(None);
        };
        let Ok(opts) = crate::settings::core::YomichanOptions::decode_settings_blob(&blob) else {
            return Ok(None);
        };
        let mut dicts = std::collections::HashSet::new();
        for profile_ptr in opts.profiles().values() {
            let profile = profile_ptr.read();
            if profile
                .options()
                .general()
                .language
                .eq_ignore_ascii_case(lang)
            {
                for (name, dict_opts) in profile.dictionaries() {
                    if dict_opts.enabled && dict_opts.use_deinflections {
                        let key = if dict_opts.name.is_empty() {
                            name
                        } else {
                            &dict_opts.name
                        };
                        dicts.insert(key.clone());
                    }
                }
            }
        }
        if dicts.is_empty() {
            Ok(None)
        } else {
            Ok(Some(dicts))
        }
    }

    pub fn find_terms_exact_bulk(
        &self,
        term_list: &[TermExactQueryRequest],
        dictionaries: &dyn DictionarySet,
    ) -> Result<Vec<TermEntry>, Box<DictionaryDatabaseError>> {
        let mut results = Vec::new();
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT dictionary, data FROM terms WHERE expression = ? AND reading = ?",
        )?;
        for (idx, req) in term_list.iter().enumerate() {
            let rows = stmt.query_map([&req.term, &req.reading], |row| {
                let dict_str = row.get_ref(0)?.as_str()?;
                if !dictionaries.has(dict_str) {
                    return Ok(None);
                }
                let data: Vec<u8> = row.get(1)?;
                decode::<DatabaseTermEntry>(data)
                    .map(|(t, _)| Some(t))
                    .map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            1,
                            rusqlite::types::Type::Blob,
                            Box::new(e),
                        )
                    })
            })?;
            for row in rows {
                if let Some(entry) = row? {
                    results.push(entry.into_term_entry_specific(
                        TermSourceMatchSource::Term,
                        TermSourceMatchType::Exact,
                        idx,
                    ));
                }
            }
        }
        Ok(results)
    }

    pub fn find_term_meta_bulk(
        &self,
        term_list_input: &IndexSet<impl AsRef<str> + Sync>,
        dictionaries: &dyn DictionarySet,
    ) -> Result<Vec<DatabaseTermMeta>, Box<DictionaryDatabaseError>> {
        let terms_as_strings: Vec<String> = term_list_input
            .iter()
            .map(|s| s.as_ref().to_string())
            .collect();
        if terms_as_strings.is_empty() {
            return Ok(Vec::new());
        }
        let mut all_term_meta_results: Vec<DatabaseTermMeta> = Vec::new();
        let conn = self.conn.lock();
        for chunk in terms_as_strings.chunks(CHUNKS) {
            let mut chunk_index: FastHashMap<&str, usize> = FastHashMap::with_capacity(chunk.len());
            for (idx, item) in chunk.iter().enumerate() {
                chunk_index.entry(item.as_str()).or_insert(idx);
            }

            let placeholders: String = chunk.iter().map(|_| "?").collect::<Vec<_>>().join(",");
            let query = format!(
                "SELECT term, mode, data, dictionary FROM term_meta WHERE term IN ({})",
                placeholders
            );
            let mut stmt = conn.prepare_cached(&query)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(chunk), |row| {
                let dict_str = row.get_ref(3)?.as_str()?;
                if !dictionaries.has(dict_str) {
                    return Ok(None);
                }
                let dictionary = dict_str.to_string();
                let term: String = row.get(0)?;
                let mode_str = row.get_ref(1)?.as_str()?;
                let data_blob: Vec<u8> = row.get(2)?;
                let mode = match mode_str {
                    "freq" => TermMetaModeType::Freq,
                    "pitch" => TermMetaModeType::Pitch,
                    "ipa" => TermMetaModeType::Ipa,
                    _ => panic!("Unknown term meta mode: {}", mode_str),
                };
                let meta_data = match mode {
                    TermMetaModeType::Freq => DatabaseMetaMatchType::Frequency(
                        decode::<DatabaseMetaFrequency>(data_blob)
                            .map(|(t, _)| t)
                            .map_err(|e| {
                                rusqlite::Error::FromSqlConversionFailure(
                                    2,
                                    rusqlite::types::Type::Blob,
                                    Box::new(e),
                                )
                            })?,
                    ),
                    TermMetaModeType::Pitch => DatabaseMetaMatchType::Pitch(
                        decode::<DatabaseMetaPitch>(data_blob)
                            .map(|(t, _)| t)
                            .map_err(|e| {
                                rusqlite::Error::FromSqlConversionFailure(
                                    2,
                                    rusqlite::types::Type::Blob,
                                    Box::new(e),
                                )
                            })?,
                    ),
                    TermMetaModeType::Ipa => DatabaseMetaMatchType::Phonetic(
                        decode::<DatabaseMetaPhonetic>(data_blob)
                            .map(|(t, _)| t)
                            .map_err(|e| {
                                rusqlite::Error::FromSqlConversionFailure(
                                    2,
                                    rusqlite::types::Type::Blob,
                                    Box::new(e),
                                )
                            })?,
                    ),
                };
                Ok(Some((term, mode, meta_data, dictionary)))
            })?;
            for row_result in rows {
                if let Some((term, mode, data, dictionary)) = row_result? {
                    let index = chunk_index.get(term.as_str()).copied().unwrap_or(0);
                    all_term_meta_results.push(DatabaseTermMeta {
                        index,
                        term,
                        mode,
                        data,
                        dictionary,
                    });
                }
            }
        }
        Ok(all_term_meta_results)
    }

    pub fn find_terms_by_sequence_bulk(
        &self,
        items_to_query_vec: Vec<GenericQueryRequest>,
    ) -> Result<Vec<TermEntry>, Box<DictionaryDatabaseError>> {
        let mut results = Vec::new();
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT data FROM terms WHERE sequence = ? AND dictionary = ?",
        )?;
        for (idx, req) in items_to_query_vec.iter().enumerate() {
            let seq_val = match req.query_type {
                QueryType::Sequence(seq) => seq,
                _ => panic!("QueryType for sequence search must be Sequence"),
            };
            let rows = stmt.query_map(params![seq_val as i64, req.dictionary], |row| {
                let data: Vec<u8> = row.get(0)?;
                decode::<DatabaseTermEntry>(data)
                    .map(|(t, _)| t)
                    .map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            0,
                            rusqlite::types::Type::Blob,
                            Box::new(e),
                        )
                    })
            })?;
            for row in rows {
                let entry = row?;
                results.push(entry.into_term_entry_specific(
                    TermSourceMatchSource::Sequence,
                    TermSourceMatchType::Exact,
                    idx,
                ));
            }
        }
        Ok(results)
    }

    pub fn find_tag_meta_bulk(
        &self,
        queries: &[GenericQueryRequest],
    ) -> Result<Vec<Option<DatabaseTag>>, Box<DictionaryDatabaseError>> {
        if queries.is_empty() {
            return Ok(Vec::new());
        }
        let mut results: Vec<Option<DatabaseTag>> = vec![None; queries.len()];
        let conn = self.conn.lock();
        let mut stmt =
            conn.prepare_cached("SELECT data FROM tags WHERE name = ? AND dictionary = ?")?;
        for (idx, req) in queries.iter().enumerate() {
            let name = match &req.query_type {
                QueryType::String(name) => name,
                _ => continue,
            };
            let mut rows = stmt.query_map([name, &req.dictionary], |row| {
                let data: Vec<u8> = row.get(0)?;
                decode::<DatabaseTag>(data).map(|(t, _)| t).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        0,
                        rusqlite::types::Type::Blob,
                        Box::new(e),
                    )
                })
            })?;
            if let Some(row) = rows.next() {
                let tag = row?;
                results[idx] = Some(tag);
            }
        }
        Ok(results)
    }
}

impl crate::database::DictionaryService for DictionaryDatabase {
    fn get_settings(&self) -> Result<Option<Vec<u8>>, Box<DictionaryDatabaseError>> {
        self.get_settings()
    }

    fn set_settings(&self, blob: &[u8]) -> Result<(), Box<DictionaryDatabaseError>> {
        self.set_settings(blob)
    }

    fn get_dictionary_summaries(
        &self,
    ) -> Result<Vec<DictionarySummary>, Box<DictionaryDatabaseError>> {
        self.get_dictionary_summaries()
    }

    fn remove_dictionary_by_name(&self, name: &str) -> Result<(), Box<DictionaryDatabaseError>> {
        self.remove_dictionary_by_name(name)
    }

    fn frequency_dictionary_stats(
        &self,
    ) -> Result<IndexMap<String, u32>, Box<DictionaryDatabaseError>> {
        self.frequency_dictionary_stats()
    }

    fn find_tag_meta_bulk(
        &self,
        queries: &[GenericQueryRequest],
    ) -> Result<Vec<Option<DatabaseTag>>, Box<DictionaryDatabaseError>> {
        self.find_tag_meta_bulk(queries)
    }

    fn find_term_meta_bulk(
        &self,
        keys: &indexmap::IndexSet<String>,
        enabled_dictionaries: &dyn DictionarySet,
    ) -> Result<Vec<DatabaseTermMeta>, Box<DictionaryDatabaseError>> {
        self.find_term_meta_bulk(keys, enabled_dictionaries)
    }

    fn find_terms_exact_bulk(
        &self,
        terms: &[TermExactQueryRequest],
        enabled_dictionaries: &dyn DictionarySet,
    ) -> Result<Vec<yomichanrs_importer::dictionary_database::TermEntry>, Box<DictionaryDatabaseError>> {
        self.find_terms_exact_bulk(terms, enabled_dictionaries)
    }

    fn find_terms_by_sequence_bulk(
        &self,
        queries: Vec<GenericQueryRequest>,
    ) -> Result<Vec<yomichanrs_importer::dictionary_database::TermEntry>, Box<DictionaryDatabaseError>> {
        self.find_terms_by_sequence_bulk(queries)
    }

    fn find_terms_bulk(
        &self,
        term_list: &[String],
        dictionaries: &dyn DictionarySet,
        match_type: TermSourceMatchType,
    ) -> Result<Vec<TermEntry>, Box<DictionaryDatabaseError>> {
        self.find_terms_bulk(term_list, dictionaries, match_type)
    }
}

pub fn split_optional_string_field(field: Option<String>) -> Vec<String> {
    field
        .map(|s| {
            s.split(' ')
                .map(String::from)
                .filter(|part| !part.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

pub fn split_string_field(field: String) -> Vec<String> {
    field
        .split(' ')
        .map(String::from)
        .filter(|part| !part.is_empty())
        .collect()
}

#[cfg(test)]
mod ycd {
    use super::*;
    use crate::utils::test_utils;

    #[test]
    fn find_terms_sequence_bulk() {
        let ycd = &test_utils::SHARED_DB_INSTANCE;
        let queries = &[QueryType::Sequence(0)];
        let queries_generic_req =
            GenericQueryRequest::from_query_type_slice_to_vec(queries, "小学館 西和中辞典 第2版");
        let entries = ycd.find_terms_by_sequence_bulk(queries_generic_req);
        match entries {
            Ok(entries) => {
                assert!(
                    !entries.is_empty(),
                    "Expected entries for sequence bulk search"
                );
                entries.into_iter().for_each(|entry| {
                    //dbg!(&entry);
                });
            }
            Err(e) => panic!("find_terms_sequence_bulk_failed: {e}"),
        };
    }

    #[test]
    fn verify_data_integrity() {
        let ycd = &test_utils::SHARED_DB_INSTANCE;
        let conn = ycd.conn.lock();
        let data: Vec<u8> = conn
            .query_row("SELECT data FROM terms LIMIT 1", [], |row| row.get(0))
            .expect("Failed to get data from terms");
        let decoded = decode::<DatabaseTermEntry>(data);
        match decoded {
            Ok((entry, _)) => {
                println!("Successfully decoded entry: {:?}", entry.id);
            }
            Err(e) => {
                panic!("Failed to decode DatabaseTermEntry: {:?}", e);
            }
        }
    }

    #[test]
    fn read_only_find_deinflection_forms_respects_dictionary_filter() {
        use crate::settings::core::{DictionaryOptions, YomichanOptions};
        use native_model::encode;

        let dir = std::env::temp_dir().join(format!("ycd_ro_deinf_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test.ycd");

        {
            let db = DictionaryDatabase::try_new(&db_path).unwrap();
            let make_entry = |id: &str, dict: &str, form_of: &str, rules: &[&str]| {
                DatabaseTermEntry {
                    id: id.to_string(),
                    expression: "criados".to_string(),
                    reading: String::new(),
                    expression_reverse: "sodairc".to_string(),
                    reading_reverse: String::new(),
                    definition_tags: Some("non-lemma".to_string()),
                    tags: None,
                    rules: "n".to_string(),
                    score: 0,
                    glossary: vec![TermGlossaryGroupType::Deinflection(
                        TermGlossaryDeinflection {
                            form_of: form_of.into(),
                            rules: rules.iter().map(|r| (*r).into()).collect(),
                        },
                    )],
                    sequence: Some(0),
                    term_tags: None,
                    dictionary: dict.to_string(),
                    file_path: String::new(),
                }
            };
            let e1 = make_entry("id1", "wty-es-en", "criada", &["plural", "masculine"]);
            let e2 = make_entry("id2", "other-dict", "other_target", &["plural"]);
            let conn = db.conn.lock();
            for entry in [&e1, &e2] {
                let blob = encode(entry).unwrap();
                conn.execute(
                    "INSERT INTO terms (id, expression, reading, expression_reverse, reading_reverse, sequence, dictionary, data)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        entry.id,
                        entry.expression,
                        entry.reading,
                        entry.expression_reverse,
                        entry.reading_reverse,
                        entry.sequence.unwrap_or(0) as i64,
                        entry.dictionary,
                        blob,
                    ],
                )
                .unwrap();
            }
            drop(conn);

            let mut opts = YomichanOptions::new();
            {
                let pf = opts.get_current_profile().unwrap();
                let mut pf_guard = pf.write();
                pf_guard.set_language("es");
                pf_guard.dictionaries_mut().insert(
                    "wty-es-en".to_string(),
                    DictionaryOptions::new("wty-es-en".to_string()),
                );
            }
            let blob = opts.encode_json().unwrap();
            db.set_settings(&blob).unwrap();
        }

        let ro_db = DictionaryDatabase::try_open_read_only(&db_path).unwrap();
        let es_dicts = ro_db.deinflection_dictionaries_for_language("es").unwrap();
        assert_eq!(
            es_dicts.as_ref().map(|s| s.contains("wty-es-en")),
            Some(true)
        );
        let de_dicts = ro_db.deinflection_dictionaries_for_language("de").unwrap();
        assert!(de_dicts.is_none());

        let filtered = ro_db
            .find_deinflection_forms("criados", es_dicts.as_ref())
            .unwrap();
        assert_eq!(
            filtered,
            vec![(
                "criada".to_string(),
                vec!["plural".to_string(), "masculine".to_string()]
            )]
        );

        let unfiltered = ro_db.find_deinflection_forms("criados", None).unwrap();
        assert_eq!(unfiltered.len(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
