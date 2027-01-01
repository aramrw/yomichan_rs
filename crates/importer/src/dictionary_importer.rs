//! Contains the main logic for importing a Yomichan dictionary.

use crate::dictionary_data::{
    DictionaryDataTag, TermGlossaryImage, YomichanIndexFile, dictionary_data_util,
};
use crate::dictionary_database::{
    DatabaseDictionaryData, DatabaseKanjiEntry, DatabaseMetaFrequency, DatabaseMetaMatchType,
    DatabaseTag, DatabaseTermEntry, DatabaseTermEntryTuple, MediaDataArrayBufferContent,
};
use crate::errors::{DictionaryFileError, ImportError, ImportZipError, TagBankFileError};
use crate::structured_content::FastTermEntryItem;
use std::io::Read;

use chrono::prelude::*;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_with::{NoneAsEmptyString, serde_as};
use std::fmt::Debug;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::{fs, io};
use tinyzip::{Archive, Compression};

#[cfg(feature = "trace")]
use tracing::debug;

#[cfg(feature = "rayon")]
use rayon::prelude::*;

/// The steps of the import process.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ImportSteps {
    /// The import process has not started.
    Uninitialized,
    /// Validating the index file.
    ValidateIndex,
    /// Validating the schema of the dictionary files.
    ValidateSchema,
    /// Formatting the dictionary data.
    FormatDictionary,
    /// Importing media files.
    ImportMedia,
    /// Importing data files.
    ImportData,
    /// The import process has completed.
    Completed,
}

/// The names of the compiled schema files.
#[allow(clippy::enum_variant_names)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum CompiledSchemaNames {
    /// A file containing term entries.
    TermBank,
    /// Metadata & information for terms.
    /// This currently includes `frequency data` and `pitch accent` data.
    TermMetaBank,
    /// A file containing kanji entries.
    KanjiBank,
    /// A file containing kanji metadata.
    KanjiMetaBank,
    /// Data file containing tag information for terms and kanji.
    TagBank,
}

/// The 2 types of frequency dictionaries
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FrequencyMode {
    /// Based on occurrence count.
    #[serde(rename = "occurrence-based")]
    OccurrenceBased,
    /// Based on rank.
    #[serde(rename = "rank-based")]
    RankBased,
}

/// Final details about the Dictionary and it's import process.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DictionarySummary {
    /// Name of the dictionary.
    pub title: String,
    /// Revision of the dictionary.
    /// This value is only used for displaying information.
    pub revision: String,
    /// Whether or not this dictionary contains sequencing information for related terms.
    pub sequenced: Option<bool>,
    /// The minimum Yomitan version necessary for the dictionary to function
    pub minimum_yomitan_version: Option<String>,
    /// Format of data found in the JSON data files.
    pub version: Option<u8>,
    /// Date the dictionary was added to the db.
    pub import_date: DateTime<Local>,
    /// Whether or not wildcards can be used for the search query.
    ///
    /// Rather than searching for the source text exactly,
    /// the text will only be required to be a prefix of an existing term.
    /// For example, scanning `読み` will effectively search for `読み*`
    /// which may bring up additional results such as `読み方`.
    pub prefix_wildcards_supported: bool,
    /// The counts of the dictionary.
    pub counts: SummaryCounts,
    /// The styles of the dictionary.
    pub styles: String,
    /// Whether the dictionary is updatable.
    pub is_updatable: bool,
    /// The URL of the index file.
    pub index_url: Option<String>,
    /// The URL to download the dictionary from.
    pub download_url: Option<String>,
    /// The author of the dictionary.
    pub author: Option<String>,
    /// URL for the source of the dictionary.
    pub url: Option<String>,
    /// Description of the dictionary data.
    pub description: Option<String>,
    /// Attribution information for the dictionary data.
    pub attribution: Option<String>,
    /// Language of the terms in the dictionary.
    pub source_language: Option<String>,
    /// Main language of the definitions in the dictionary.
    pub target_language: Option<String>,
    /// (See: [FrequencyMode])
    pub frequency_mode: Option<FrequencyMode>,
}

/// An error that can occur when creating a dictionary summary.
#[derive(thiserror::Error, Debug)]
pub enum DictionarySummaryError {
    /// The dictionary is incompatible with the current version of Yomitan.
    #[error(
        "dictionary is incompatible with current version of Yomitan: (${yomitan_version}; minimum required: ${minimum_required_yomitan_version}); dictionary: {dictionary}"
    )]
    IncompatibleYomitanVersion {
        yomitan_version: String,
        minimum_required_yomitan_version: String,
        dictionary: String,
    },
    /// The index data is invalid because `is_updatable` is false.
    #[error("invalid index data: `is_updatable` exists but is false")]
    InvalidIndexIsNotUpdatabale,
    /// Generic error that can mean many things went wrong
    #[error("index url: {url} is not a valid url\nreason: {err}")]
    InvalidIndexUrl { url: String, err: url::ParseError },
}

impl DictionarySummary {
    fn new(
        index: YomichanIndexFile,
        prefix_wildcards_supported: bool,
        details: SummaryDetails,
    ) -> Result<Self, DictionarySummaryError> {
        let import_date: DateTime<Local> = Local::now();
        let SummaryDetails {
            prefix_wildcard_supported: _,
            counts,
            styles,
            yomitan_version,
        } = details;
        let YomichanIndexFile {
            title,
            revision,
            sequenced,
            format: _,
            version,
            minimum_yomitan_version,
            is_updatable,
            index_url,
            download_url,
            author,
            url,
            description,
            attribution,
            source_language,
            target_language,
            frequency_mode,
            tag_meta: _,
        } = index;

        if yomitan_version == "0.0.0.0" {
            // running development version
        } else if let Some(minimum_yomitan_version) = &minimum_yomitan_version {
            if dictionary_data_util::compare_revisions(&yomitan_version, minimum_yomitan_version) {
                return Err(DictionarySummaryError::IncompatibleYomitanVersion {
                    yomitan_version,
                    minimum_required_yomitan_version: minimum_yomitan_version.clone(),
                    dictionary: title,
                });
            }
        }

        if let Some(is_updatable) = is_updatable {
            if !is_updatable {
                return Err(DictionarySummaryError::InvalidIndexIsNotUpdatabale);
            }
            if let Some(index_url) = &index_url {
                if let Err(err) = dictionary_data_util::validate_url(index_url) {
                    return Err(DictionarySummaryError::InvalidIndexUrl {
                        url: index_url.clone(),
                        err,
                    });
                }
            }
            if let Some(download_url) = &download_url {
                if let Err(err) = dictionary_data_util::validate_url(download_url) {
                    return Err(DictionarySummaryError::InvalidIndexUrl {
                        url: download_url.clone(),
                        err,
                    });
                }
            }
        }

        let res = Self {
            title,
            revision,
            sequenced,
            minimum_yomitan_version,
            version,
            import_date,
            prefix_wildcards_supported,
            counts,
            styles,
            is_updatable: is_updatable.unwrap_or_default(),
            index_url,
            download_url,
            author,
            url,
            description,
            attribution,
            source_language,
            target_language,
            frequency_mode,
        };
        Ok(res)
    }
}

/// The details of a dictionary summary.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SummaryDetails {
    /// Whether prefix wildcards are supported.
    pub prefix_wildcard_supported: bool,
    /// The counts of the dictionary.
    pub counts: SummaryCounts,
    /// The styles of the dictionary.
    pub styles: String,
    /// The version of Yomitan.
    pub yomitan_version: String,
}

/// The counts of a dictionary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SummaryCounts {
    /// The number of terms.
    pub terms: SummaryItemCount,
    /// The number of term metadata entries.
    pub term_meta: SummaryMetaCount,
    /// The number of kanji.
    pub kanji: SummaryItemCount,
    /// The number of kanji metadata entries.
    pub kanji_meta: SummaryMetaCount,
    /// The number of tag metadata entries.
    pub tag_meta: SummaryItemCount,
    /// The number of media files.
    pub media: SummaryItemCount,
}

impl SummaryCounts {
    fn new(
        term_len: usize,
        term_meta_len: usize,
        tag_len: usize,
        kanji_len: usize,
        kanji_meta_len: usize,
        term_meta_counts: MetaCounts,
        kanji_meta_counts: MetaCounts,
    ) -> Self {
        Self {
            terms: SummaryItemCount {
                total: term_len as u16,
            },
            term_meta: SummaryMetaCount {
                total: term_meta_len as u16,
                meta: term_meta_counts,
            },
            tag_meta: SummaryItemCount {
                total: tag_len as u16,
            },
            kanji_meta: SummaryMetaCount {
                total: kanji_meta_len as u16,
                meta: kanji_meta_counts,
            },
            kanji: SummaryItemCount {
                total: kanji_len as u16,
            },
            // Can't deserialize media (yet).
            media: SummaryItemCount { total: 0 },
        }
    }
}

/// The count of a summary item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SummaryItemCount {
    /// The total number of items.
    pub total: u16,
}

impl SummaryItemCount {}

/// The count of a summary metadata item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SummaryMetaCount {
    /// The total number of items.
    pub total: u16,
    /// The counts of the metadata types.
    pub meta: MetaCounts,
}

/// The counts of the metadata types.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
pub struct MetaCounts {
    /// The number of frequency metadata entries.
    pub freq: u32,
    /// The number of pitch metadata entries.
    pub pitch: u32,
    /// The number of IPA metadata entries.
    pub ipa: u32,
}

impl MetaCounts {
    fn count_kanji_metas(kanji_metas: &[DatabaseMetaFrequency]) -> Self {
        MetaCounts {
            freq: kanji_metas.len() as u32,
            ..Default::default()
        }
    }
    fn count_term_metas(metas: &[DatabaseMetaMatchType]) -> Self {
        let mut meta_counts = MetaCounts::default();

        for database_meta_match_type in metas.iter() {
            match database_meta_match_type {
                DatabaseMetaMatchType::Frequency(_) => meta_counts.freq += 1,
                DatabaseMetaMatchType::Pitch(_) => meta_counts.pitch += 1,
                DatabaseMetaMatchType::Phonetic(_) => meta_counts.ipa += 1,
            }
        }

        meta_counts
    }
}

/// The type of image import.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ImageImportMatchType {
    /// An image.
    Image,
    /// An image in structured content.
    StructuredContentImage,
}

/// A requirement for importing an image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImageImportRequirement {
    /// This is of type [`ImageImportType::Image`]
    image_type: ImageImportMatchType,
    target: TermGlossaryImage,
    source: TermGlossaryImage,
    entry: DatabaseTermEntry,
}

/// A requirement for importing an image from structured content.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StructuredContentImageImportRequirement {
    /// This is of type [`ImageImportType::StructuredContentImage`]
    image_type: ImageImportMatchType,
    target: TermGlossaryImage,
    source: TermGlossaryImage,
    entry: DatabaseTermEntry,
}

/// The context for an import requirement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportRequirementContext {
    //file_map: ArchiveFileMap,
    media: IndexMap<String, MediaDataArrayBufferContent>,
}
/// Deserializable type mapping a `kanji_bank_$i.json` file.
pub type KanjiBank = Vec<DatabaseKanjiEntry>;

/// Six-element array layout matching Yomitan `kanji_bank_*.json` entries
/// (`[character, onyomi, kunyomi, tags, meanings, stats]`).
#[serde_as]
#[derive(Deserialize)]
struct KanjiBankItem(
    String,
    #[serde_as(as = "NoneAsEmptyString")] Option<String>,
    #[serde_as(as = "NoneAsEmptyString")] Option<String>,
    #[serde_as(as = "NoneAsEmptyString")] Option<String>,
    Vec<String>,
    Option<IndexMap<String, String>>,
);

/// A parsed batch of dictionary items emitted while streaming an archive via
/// [`import_dictionary_streaming`].
pub enum ImportBatch {
    /// Parsed term definition entries from a `term_bank_*.json` file.
    Terms(Vec<DatabaseTermEntryTuple>),
    /// Parsed term metadata (frequency, pitch accent, IPA) from a `term_meta_bank_*.json` file.
    TermMeta(Vec<DatabaseMetaMatchType>),
    /// Parsed kanji entries from a `kanji_bank_*.json` file.
    Kanji(Vec<DatabaseKanjiEntry>),
    /// Parsed kanji metadata from a `kanji_meta_bank_*.json` file.
    KanjiMeta(Vec<DatabaseMetaFrequency>),
    /// Parsed tag definitions from a `tag_bank_*.json` file or `index.json`.
    Tags(Vec<DatabaseTag>),
}

/// Deterministic 8-hex-char FNV-1a prefix derived from the dictionary title so
/// sequential primary keys are unique across dictionaries without per-row UUIDs.
fn dict_id_prefix(dict_name: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in dict_name.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let folded = ((hash >> 32) ^ hash) as u32;
    format!("{folded:08x}")
}

/// Returns true for macOS archive metadata (`__MACOSX/` directories or `._*` AppleDouble files).
pub(crate) fn is_ignored_archive_entry(path: &str) -> bool {
    let mut segments = path
        .split(['/', '\\'])
        .filter(|seg| !seg.is_empty());
    let mut last_seg = "";
    for seg in &mut segments {
        if seg == "__MACOSX" {
            return true;
        }
        last_seg = seg;
    }
    last_seg.starts_with("._")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BankKind {
    Index,
    Styles,
    TagBank,
    KanjiMetaBank,
    KanjiBank,
    TermMetaBank,
    TermBank,
}

fn classify_bank_file(path_str: &str) -> Option<BankKind> {
    if path_str.is_empty() || path_str.ends_with('/') || is_ignored_archive_entry(path_str) {
        return None;
    }
    let file_name = path_str
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path_str);
    if file_name.is_empty() || file_name.starts_with("._") {
        return None;
    }

    if file_name.contains("term_bank") {
        Some(BankKind::TermBank)
    } else if file_name.contains("index.json") {
        Some(BankKind::Index)
    } else if file_name == "styles.css" {
        Some(BankKind::Styles)
    } else if file_name.contains("term_meta_bank") {
        Some(BankKind::TermMetaBank)
    } else if file_name.contains("kanji_meta_bank") {
        Some(BankKind::KanjiMetaBank)
    } else if file_name.contains("kanji_bank") {
        Some(BankKind::KanjiBank)
    } else if file_name.contains("tag_bank") {
        Some(BankKind::TagBank)
    } else {
        None
    }
}

enum SourceBank<'a> {
    ZipSlice {
        path: PathBuf,
        compressed: &'a [u8],
        compression: Compression,
        uncompressed_size: usize,
    },
    DiskFile(PathBuf),
}

impl<'a> SourceBank<'a> {
    fn path(&self) -> &Path {
        match self {
            SourceBank::ZipSlice { path, .. } => path,
            SourceBank::DiskFile(path) => path,
        }
    }

    fn read_bytes(&self) -> Result<Vec<u8>, String> {
        match self {
            SourceBank::ZipSlice {
                path,
                compressed,
                compression,
                uncompressed_size,
            } => match compression {
                Compression::Stored => Ok(compressed.to_vec()),
                Compression::Deflated => {
                    // Cap preallocation against bogus headers while avoiding reallocations for normal banks.
                    let cap = (*uncompressed_size).min(64 * 1024 * 1024);
                    let mut out = Vec::with_capacity(cap);
                    let mut decoder = flate2::read::DeflateDecoder::new(*compressed);
                    decoder
                        .read_to_end(&mut out)
                        .map_err(|e| format!("Failed to inflate {:?}: {}", path, e))?;
                    Ok(out)
                }
                _ => Err(format!("Unsupported zip compression for {:?}", path)),
            },
            SourceBank::DiskFile(path) => {
                fs::read(path).map_err(|e| format!("Failed to read {:?}: {}", path, e))
            }
        }
    }
}

struct CollectedSources<'a> {
    index: Option<SourceBank<'a>>,
    styles_candidates: Vec<SourceBank<'a>>,
    tag_banks: Vec<SourceBank<'a>>,
    kanji_meta_banks: Vec<SourceBank<'a>>,
    kanji_banks: Vec<SourceBank<'a>>,
    term_meta_banks: Vec<SourceBank<'a>>,
    term_banks: Vec<SourceBank<'a>>,
}

impl<'a> CollectedSources<'a> {
    fn new() -> Self {
        Self {
            index: None,
            styles_candidates: Vec::new(),
            tag_banks: Vec::with_capacity(2),
            kanji_meta_banks: Vec::with_capacity(1),
            kanji_banks: Vec::with_capacity(2),
            term_meta_banks: Vec::with_capacity(8),
            term_banks: Vec::with_capacity(16),
        }
    }

    fn push_bank(&mut self, kind: BankKind, bank: SourceBank<'a>) {
        match kind {
            BankKind::Index => self.index = Some(bank),
            BankKind::Styles => self.styles_candidates.push(bank),
            BankKind::TagBank => self.tag_banks.push(bank),
            BankKind::KanjiMetaBank => self.kanji_meta_banks.push(bank),
            BankKind::KanjiBank => self.kanji_banks.push(bank),
            BankKind::TermMetaBank => self.term_meta_banks.push(bank),
            BankKind::TermBank => self.term_banks.push(bank),
        }
    }

    fn take_matching_styles(&mut self) -> String {
        let index_parent = self
            .index
            .as_ref()
            .and_then(|src| src.path().parent().map(Path::to_path_buf));
        let styles_src = self
            .styles_candidates
            .iter()
            .find(|cand| cand.path().parent().map(Path::to_path_buf) == index_parent);
        match styles_src {
            Some(src) => src
                .read_bytes()
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .unwrap_or_default(),
            None => String::new(),
        }
    }
}

fn collect_zip_sources<'a>(zip_bytes: &'a [u8]) -> Result<CollectedSources<'a>, ImportError> {
    let archive = Archive::open(zip_bytes)
        .map_err(|e| ImportError::Custom(format!("Failed to open zip archive: {e:?}")))?;

    let mut path_buf = [0u8; 2048];
    let mut sources = CollectedSources::new();

    for entry in archive.entries() {
        let entry = entry
            .map_err(|e| ImportError::Custom(format!("Failed to read zip entry: {e:?}")))?;
        let path_bytes = entry
            .read_path(&mut path_buf)
            .map_err(|e| ImportError::Custom(format!("Failed to read zip entry path: {e:?}")))?;
        let name_str = String::from_utf8_lossy(path_bytes);

        let Some(kind) = classify_bank_file(&name_str) else {
            continue;
        };

        let compression = entry
            .compression()
            .map_err(|e| ImportError::Custom(format!("Failed to read zip compression: {e:?}")))?;
        let range = entry
            .data_range()
            .map_err(|e| ImportError::Custom(format!("Failed to locate zip payload: {e:?}")))?;
        let start = range.data_range.start as usize;
        let end = range.data_range.end as usize;
        let compressed = &zip_bytes[start..end];
        let uncompressed_size = entry.uncompressed_size() as usize;

        sources.push_bank(
            kind,
            SourceBank::ZipSlice {
                path: PathBuf::from(name_str.as_ref()),
                compressed,
                compression,
                uncompressed_size,
            },
        );
    }

    Ok(sources)
}

fn collect_dir_sources(dir: &Path) -> Result<CollectedSources<'static>, ImportError> {
    let mut sources = CollectedSources::new();
    collect_dir_sources_recursive(dir, &mut sources)?;
    Ok(sources)
}

fn collect_dir_sources_recursive(
    dir: &Path,
    sources: &mut CollectedSources<'static>,
) -> Result<(), io::Error> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if file_name == "__MACOSX" || file_name.starts_with("._") {
            continue;
        }
        if path.is_dir() {
            collect_dir_sources_recursive(&path, sources)?;
        } else if let Some(kind) = classify_bank_file(file_name) {
            sources.push_bank(kind, SourceBank::DiskFile(path));
        }
    }
    Ok(())
}

/// Imports an entire Yomichan/Yomitan dictionary from a `.zip` archive or extracted directory
/// into memory as [`DatabaseDictionaryData`].
///
/// For large dictionaries where lower peak memory is preferred, use [`import_dictionary_streaming`].
pub fn import_dictionary<P: AsRef<Path>>(path: P) -> Result<DatabaseDictionaryData, ImportError> {
    let path = path.as_ref();
    #[cfg(feature = "trace")]
    debug!("{path:?}");

    if path.is_dir() {
        let sources = collect_dir_sources(path)?;
        run_import_collect(sources)
    } else {
        if !path.exists() {
            return Err(ImportError::Zip(ImportZipError::DoesNotExist(
                path.to_path_buf(),
            )));
        }
        let zip_bytes = fs::read(path).map_err(|e| ImportError::Zip(ImportZipError::Io(e)))?;
        let sources = collect_zip_sources(&zip_bytes)?;
        run_import_collect(sources)
    }
}

/// Streams parsed [`ImportBatch`] chunks from a `.zip` archive or extracted directory directly
/// to `on_batch` as bank workers finish, returning the validated [`DictionarySummary`].
///
/// `on_batch` may be invoked concurrently when the `rayon` feature is enabled.
pub fn import_dictionary_streaming<P, F>(path: P, on_batch: F) -> Result<DictionarySummary, ImportError>
where
    P: AsRef<Path>,
    F: Fn(ImportBatch) -> Result<(), ImportError> + Send + Sync,
{
    let path = path.as_ref();
    #[cfg(feature = "trace")]
    debug!("{path:?}");

    if path.is_dir() {
        let sources = collect_dir_sources(path)?;
        run_import_streaming(sources, &on_batch)
    } else {
        if !path.exists() {
            return Err(ImportError::Zip(ImportZipError::DoesNotExist(
                path.to_path_buf(),
            )));
        }
        let zip_bytes = fs::read(path).map_err(|e| ImportError::Zip(ImportZipError::Io(e)))?;
        let sources = collect_zip_sources(&zip_bytes)?;
        run_import_streaming(sources, &on_batch)
    }
}

fn build_validated_summary(sources: &mut CollectedSources<'_>) -> Result<(DictionarySummary, String), ImportError> {
    let index_source = sources
        .index
        .as_ref()
        .ok_or_else(|| ImportError::Custom("Dictionary archive is missing index.json".to_string()))?;
    let index_path = index_source.path().to_path_buf();
    let index_bytes = index_source.read_bytes().map_err(ImportError::Custom)?;
    let index = YomichanIndexFile::convert_index_bytes(&index_bytes, index_path)?;

    let styles = sources.take_matching_styles();
    let yomitan_version = env!("CARGO_PKG_VERSION").to_string();
    let empty_counts = SummaryCounts::new(
        0,
        0,
        0,
        0,
        0,
        MetaCounts::default(),
        MetaCounts::default(),
    );
    let summary_details = SummaryDetails {
        prefix_wildcard_supported: false,
        counts: empty_counts,
        styles,
        yomitan_version,
    };
    let summary = DictionarySummary::new(index, false, summary_details)?;
    let id_prefix = dict_id_prefix(&summary.title);
    Ok((summary, id_prefix))
}

#[cfg(feature = "rayon")]
fn map_banks_parallel<'a, T, F>(banks: &[SourceBank<'a>], map_fn: F) -> Result<Vec<T>, ImportError>
where
    F: Fn(usize, &SourceBank<'a>) -> Result<Vec<T>, String> + Send + Sync,
    T: Send,
{
    let nested: Result<Vec<Vec<T>>, String> = banks
        .par_iter()
        .enumerate()
        .map(|(bank_idx, bank)| map_fn(bank_idx, bank))
        .collect();
    nested
        .map(|vecs| vecs.into_iter().flatten().collect())
        .map_err(ImportError::Custom)
}

#[cfg(not(feature = "rayon"))]
fn map_banks_parallel<'a, T, F>(banks: &[SourceBank<'a>], map_fn: F) -> Result<Vec<T>, ImportError>
where
    F: Fn(usize, &SourceBank<'a>) -> Result<Vec<T>, String>,
{
    let nested: Result<Vec<Vec<T>>, String> = banks
        .iter()
        .enumerate()
        .map(|(bank_idx, bank)| map_fn(bank_idx, bank))
        .collect();
    nested
        .map(|vecs| vecs.into_iter().flatten().collect())
        .map_err(ImportError::Custom)
}

#[cfg(feature = "rayon")]
fn for_each_bank_parallel<'a, F>(banks: &[SourceBank<'a>], work: F) -> Result<(), ImportError>
where
    F: Fn(usize, &SourceBank<'a>) -> Result<(), String> + Send + Sync,
{
    banks
        .par_iter()
        .enumerate()
        .try_for_each(|(bank_idx, bank)| work(bank_idx, bank))
        .map_err(ImportError::Custom)
}

#[cfg(not(feature = "rayon"))]
fn for_each_bank_parallel<'a, F>(banks: &[SourceBank<'a>], work: F) -> Result<(), ImportError>
where
    F: Fn(usize, &SourceBank<'a>) -> Result<(), String>,
{
    banks
        .iter()
        .enumerate()
        .try_for_each(|(bank_idx, bank)| work(bank_idx, bank))
        .map_err(ImportError::Custom)
}

fn run_import_collect(mut sources: CollectedSources<'_>) -> Result<DatabaseDictionaryData, ImportError> {
    let (mut summary, id_prefix) = build_validated_summary(&mut sources)?;
    let dict_name = summary.title.clone();

    let tag_list = map_banks_parallel(&sources.tag_banks, |bank_idx, bank| {
        let bytes = bank.read_bytes()?;
        convert_tag_bank_bytes(&bytes, bank.path(), &dict_name, &id_prefix, bank_idx)
    })?;

    let term_list = map_banks_parallel(&sources.term_banks, |bank_idx, bank| {
        let bytes = bank.read_bytes()?;
        convert_term_bank_bytes(bytes, bank.path(), &dict_name, &id_prefix, bank_idx)
    })?;

    let kanji_meta_list = map_banks_parallel(&sources.kanji_meta_banks, |bank_idx, bank| {
        let bytes = bank.read_bytes()?;
        DatabaseMetaMatchType::convert_kanji_meta_bytes(
            bytes,
            bank.path().to_path_buf(),
            &dict_name,
            &id_prefix,
            bank_idx,
        )
        .map_err(|e| e.to_string())
    })?;

    let term_meta_list = map_banks_parallel(&sources.term_meta_banks, |bank_idx, bank| {
        let bytes = bank.read_bytes()?;
        DatabaseMetaMatchType::convert_term_meta_bytes(
            bytes,
            bank.path().to_path_buf(),
            &dict_name,
            &id_prefix,
            bank_idx,
        )
        .map_err(|e| e.to_string())
    })?;

    let kanji_list = map_banks_parallel(&sources.kanji_banks, |_bank_idx, bank| {
        let bytes = bank.read_bytes()?;
        convert_kanji_bank_bytes(bytes, bank.path(), &dict_name)
    })?;

    let term_meta_counts = MetaCounts::count_term_metas(&term_meta_list);
    let kanji_meta_counts = MetaCounts::count_kanji_metas(&kanji_meta_list);

    summary.counts = SummaryCounts::new(
        term_list.len(),
        term_meta_list.len(),
        tag_list.len(),
        kanji_list.len(),
        kanji_meta_list.len(),
        term_meta_counts,
        kanji_meta_counts,
    );

    Ok(DatabaseDictionaryData {
        tag_list,
        kanji_meta_list,
        kanji_list,
        term_meta_list,
        term_list,
        summary,
    })
}

fn run_import_streaming<F>(
    mut sources: CollectedSources<'_>,
    on_batch: &F,
) -> Result<DictionarySummary, ImportError>
where
    F: Fn(ImportBatch) -> Result<(), ImportError> + Send + Sync,
{
    let (mut summary, id_prefix) = build_validated_summary(&mut sources)?;
    let dict_name = summary.title.clone();

    let term_len = AtomicUsize::new(0);
    let term_meta_len = AtomicUsize::new(0);
    let tag_len = AtomicUsize::new(0);
    let kanji_len = AtomicUsize::new(0);
    let kanji_meta_len = AtomicUsize::new(0);
    let term_freq_count = AtomicU32::new(0);
    let term_pitch_count = AtomicU32::new(0);
    let term_ipa_count = AtomicU32::new(0);
    let kanji_freq_count = AtomicU32::new(0);

    for_each_bank_parallel(&sources.tag_banks, |bank_idx, bank| {
        let bytes = bank.read_bytes()?;
        let tags = convert_tag_bank_bytes(&bytes, bank.path(), &dict_name, &id_prefix, bank_idx)?;
        if !tags.is_empty() {
            tag_len.fetch_add(tags.len(), Ordering::Relaxed);
            on_batch(ImportBatch::Tags(tags)).map_err(|e| e.to_string())?;
        }
        Ok(())
    })?;

    for_each_bank_parallel(&sources.kanji_banks, |_bank_idx, bank| {
        let bytes = bank.read_bytes()?;
        let kanji = convert_kanji_bank_bytes(bytes, bank.path(), &dict_name)?;
        if !kanji.is_empty() {
            kanji_len.fetch_add(kanji.len(), Ordering::Relaxed);
            on_batch(ImportBatch::Kanji(kanji)).map_err(|e| e.to_string())?;
        }
        Ok(())
    })?;

    for_each_bank_parallel(&sources.kanji_meta_banks, |bank_idx, bank| {
        let bytes = bank.read_bytes()?;
        let metas = DatabaseMetaMatchType::convert_kanji_meta_bytes(
            bytes,
            bank.path().to_path_buf(),
            &dict_name,
            &id_prefix,
            bank_idx,
        )
        .map_err(|e| e.to_string())?;
        if !metas.is_empty() {
            kanji_meta_len.fetch_add(metas.len(), Ordering::Relaxed);
            kanji_freq_count.fetch_add(metas.len() as u32, Ordering::Relaxed);
            on_batch(ImportBatch::KanjiMeta(metas)).map_err(|e| e.to_string())?;
        }
        Ok(())
    })?;

    for_each_bank_parallel(&sources.term_meta_banks, |bank_idx, bank| {
        let bytes = bank.read_bytes()?;
        let metas = DatabaseMetaMatchType::convert_term_meta_bytes(
            bytes,
            bank.path().to_path_buf(),
            &dict_name,
            &id_prefix,
            bank_idx,
        )
        .map_err(|e| e.to_string())?;
        if !metas.is_empty() {
            let counts = MetaCounts::count_term_metas(&metas);
            term_meta_len.fetch_add(metas.len(), Ordering::Relaxed);
            term_freq_count.fetch_add(counts.freq, Ordering::Relaxed);
            term_pitch_count.fetch_add(counts.pitch, Ordering::Relaxed);
            term_ipa_count.fetch_add(counts.ipa, Ordering::Relaxed);
            on_batch(ImportBatch::TermMeta(metas)).map_err(|e| e.to_string())?;
        }
        Ok(())
    })?;

    for_each_bank_parallel(&sources.term_banks, |bank_idx, bank| {
        let bytes = bank.read_bytes()?;
        let terms = convert_term_bank_bytes(bytes, bank.path(), &dict_name, &id_prefix, bank_idx)?;
        if !terms.is_empty() {
            term_len.fetch_add(terms.len(), Ordering::Relaxed);
            on_batch(ImportBatch::Terms(terms)).map_err(|e| e.to_string())?;
        }
        Ok(())
    })?;

    let term_meta_counts = MetaCounts {
        freq: term_freq_count.load(Ordering::Relaxed),
        pitch: term_pitch_count.load(Ordering::Relaxed),
        ipa: term_ipa_count.load(Ordering::Relaxed),
    };
    let kanji_meta_counts = MetaCounts {
        freq: kanji_freq_count.load(Ordering::Relaxed),
        ..Default::default()
    };

    summary.counts = SummaryCounts::new(
        term_len.load(Ordering::Relaxed),
        term_meta_len.load(Ordering::Relaxed),
        tag_len.load(Ordering::Relaxed),
        kanji_len.load(Ordering::Relaxed),
        kanji_meta_len.load(Ordering::Relaxed),
        term_meta_counts,
        kanji_meta_counts,
    );

    Ok(summary)
}

/// Processes paths in parallel using Rayon.
#[cfg(feature = "rayon")]
pub fn process_paths<P, F, T, E>(paths: P, map_fn: F) -> Result<Vec<T>, E>
where
    P: IntoParallelIterator,
    F: Fn(P::Item) -> Result<Vec<T>, E> + Send + Sync,
    P::Item: Send,
    T: Send,
    E: Send,
{
    // Collect the results from each parallel task.
    let nested_result: Result<Vec<Vec<T>>, E> = paths.into_par_iter().map(map_fn).collect();

    // If successful, flatten the Vec<Vec<T>> into a single Vec<T>.
    nested_result.map(|vec_of_vecs| vec_of_vecs.into_iter().flatten().collect())
}

/// Processes paths sequentially (fallback when rayon feature is disabled).
#[cfg(not(feature = "rayon"))]
pub fn process_paths<P, F, T, E>(paths: P, map_fn: F) -> Result<Vec<T>, E>
where
    P: IntoIterator,
    F: Fn(P::Item) -> Result<Vec<T>, E>,
{
    // Collect the results from each sequential task.
    let nested_result: Result<Vec<Vec<T>>, E> = paths.into_iter().map(map_fn).collect();

    // If successful, flatten the Vec<Vec<T>> into a single Vec<T>.
    nested_result.map(|vec_of_vecs| vec_of_vecs.into_iter().flatten().collect())
}

pub fn prepare_dictionary<P: AsRef<Path>>(
    dir_path: P,
) -> Result<DatabaseDictionaryData, ImportError> {
    let sources = collect_dir_sources(dir_path.as_ref())?;
    run_import_collect(sources)
}

/****************** Tag Bank Functions ******************/

fn convert_tag_bank_bytes(
    tag_bytes: &[u8],
    outpath: &Path,
    dictionary: &str,
    id_prefix: &str,
    bank_idx: usize,
) -> Result<Vec<DatabaseTag>, String> {
    let tags: Vec<DictionaryDataTag> = serde_json::from_slice(tag_bytes).map_err(|e| {
        format!(
            "Failed to deserialize tag file {:?}: {}",
            outpath, e
        )
    })?;
    Ok(tags
        .into_iter()
        .enumerate()
        .map(|(row_idx, tag)| {
            let DictionaryDataTag {
                name,
                category,
                order,
                notes,
                score,
            } = tag;
            DatabaseTag {
                id: format!("{id_prefix}:tg:{bank_idx}:{row_idx}"),
                name,
                category,
                order,
                notes,
                score,
                dictionary: dictionary.to_string(),
            }
        })
        .collect())
}

/****************** Kanji Bank Functions ******************/

fn convert_kanji_bank_bytes(
    mut json_bytes: Vec<u8>,
    outpath: &Path,
    dict_name: &str,
) -> Result<Vec<DatabaseKanjiEntry>, String> {
    #[cfg(not(feature = "simd"))]
    let items: Vec<KanjiBankItem> = {
        let _ = &mut json_bytes;
        serde_json::from_slice(&json_bytes)
            .map_err(|reason| format!("JSON deserialization failed for {:?}: {}", outpath, reason))?
    };

    #[cfg(feature = "simd")]
    let items: Vec<KanjiBankItem> = simd_json::from_slice(&mut json_bytes).map_err(|e| {
        format!(
            "JSON deserialization failed for {:?}: {}. Bytes length: {}",
            outpath,
            e,
            json_bytes.len()
        )
    })?;

    Ok(items
        .into_iter()
        .map(
            |KanjiBankItem(character, onyomi, kunyomi, tags, meanings, stats)| DatabaseKanjiEntry {
                character,
                onyomi,
                kunyomi,
                tags,
                meanings,
                stats,
                dictionary: Some(dict_name.to_owned()),
            },
        )
        .collect())
}

/****************** Term Bank Functions ******************/

fn convert_term_bank_bytes(
    mut json_bytes: Vec<u8>,
    outpath: &Path,
    dict_name: &str,
    id_prefix: &str,
    bank_idx: usize,
) -> Result<Vec<DatabaseTermEntryTuple>, String> {
    #[cfg(feature = "trace")]
    debug!(
        "deserializing: {:?}",
        outpath
            .file_name()
            .unwrap_or(Path::new("<unknown>").as_os_str())
    );

    #[cfg(not(feature = "simd"))]
    let entries: Vec<FastTermEntryItem> = {
        let _ = &mut json_bytes;
        serde_json::from_slice(&json_bytes).map_err(|reason| {
            format!(
                "JSON deserialization failed for {:?}: {}",
                outpath, reason
            )
        })?
    };

    #[cfg(feature = "simd")]
    let entries: Vec<FastTermEntryItem> = simd_json::from_slice(&mut json_bytes).map_err(|e| {
        format!(
            "JSON deserialization failed for {:?}: {}. Bytes length: {}",
            outpath,
            e,
            json_bytes.len()
        )
    })?;

    Ok(entries
        .into_iter()
        .enumerate()
        .map(|(row_idx, entry)| {
            let FastTermEntryItem {
                expression,
                reading,
                def_tags,
                rules,
                score,
                glossary,
                sequence,
                term_tags,
            } = entry;
            let id = format!("{id_prefix}:t:{bank_idx}:{row_idx}");
            let expression_reverse = rev_str(&expression);
            let reading_reverse = rev_str(&reading);
            DatabaseTermEntryTuple(
                id,
                expression.into_string(),
                reading.into_string(),
                expression_reverse,
                reading_reverse,
                def_tags.map(|s| s.into_string()),
                None, // tags field is not in TermEntryItem
                rules.into_string(),
                score,
                glossary.into_iter().map(|g| g.0).collect(),
                Some(sequence),
                Some(term_tags.into_string()),
                dict_name.to_owned(),
                String::new(),
            )
        })
        .collect())
}

#[inline]
fn rev_str(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    if s.is_ascii() {
        let mut bytes: Vec<u8> = s.as_bytes().to_vec();
        bytes.reverse();
        // Safety: reversing ASCII bytes preserves valid UTF-8.
        return unsafe { String::from_utf8_unchecked(bytes) };
    }
    s.chars().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::tempdir;
    use zip::write::SimpleFileOptions;

    #[test]
    fn test_kanji_bank_6_element_deserialization() {
        let raw = r#"[["亜","ア","つ.ぐ","",["Asia, rank next"],{"ucs":"4e9c"}]]"#.as_bytes();
        let kanji = convert_kanji_bank_bytes(
            raw.to_vec(),
            Path::new("kanji_bank_1.json"),
            "KANJIDIC",
        )
        .expect("6-element kanji bank entry must deserialize");
        assert_eq!(kanji.len(), 1);
        assert_eq!(kanji[0].character, "亜");
        assert_eq!(kanji[0].onyomi.as_deref(), Some("ア"));
        assert_eq!(kanji[0].kunyomi.as_deref(), Some("つ.ぐ"));
        assert_eq!(kanji[0].tags, None);
        assert_eq!(kanji[0].meanings, vec!["Asia, rank next"]);
        assert_eq!(kanji[0].dictionary.as_deref(), Some("KANJIDIC"));
    }

    #[test]
    fn test_is_ignored_archive_entry() {
        assert!(is_ignored_archive_entry("__MACOSX/._tag_bank_1.json"));
        assert!(is_ignored_archive_entry("dict/__MACOSX/foo.json"));
        assert!(is_ignored_archive_entry("._index.json"));
        assert!(is_ignored_archive_entry("nested/._term_bank_1.json"));
        assert!(!is_ignored_archive_entry("term_bank_1.json"));
        assert!(!is_ignored_archive_entry("dict/kanji_bank_1.json"));
    }

    #[test]
    fn test_zip_ignores_macosx_metadata_and_streams_batches() {
        let dir = tempdir().unwrap();
        let zip_path = dir.path().join("dict_with_macosx.zip");
        let file = fs::File::create(&zip_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

        // AppleDouble junk files that caused failures in real archives.
        zip.start_file("__MACOSX/._index.json", options).unwrap();
        zip.write_all(b"\x00\x05\x16\x07Mac OS X").unwrap();
        zip.start_file("__MACOSX/._tag_bank_1.json", options).unwrap();
        zip.write_all(b"\x00\x05\x16\x07junk").unwrap();
        zip.start_file("._kanji_bank_1.json", options).unwrap();
        zip.write_all(b"\x00\x05\x16\x07junk").unwrap();

        // Valid dictionary files (including 6-element kanji_bank and structured-content term_bank).
        zip.start_file("index.json", options).unwrap();
        zip.write_all(br#"{"title":"TestDict","format":3,"revision":"1"}"#).unwrap();

        zip.start_file("tag_bank_1.json", options).unwrap();
        zip.write_all(br#"[["n","partOfSpeech",0,"noun",0]]"#).unwrap();

        zip.start_file("kanji_bank_1.json", options).unwrap();
        zip.write_all(r#"[["亜","ア","","",["Asia"],{"ucs":"4e9c"}]]"#.as_bytes()).unwrap();

        zip.start_file("kanji_meta_bank_1.json", options).unwrap();
        zip.write_all(r#"[["亜","freq",10]]"#.as_bytes()).unwrap();

        zip.start_file("term_meta_bank_1.json", options).unwrap();
        zip.write_all(r#"[["猫","freq",42]]"#.as_bytes()).unwrap();

        zip.start_file("term_bank_1.json", options).unwrap();
        zip.write_all(
            r#"[["猫","ねこ","n","",100,[{"type":"structured-content","content":"cat"}],1,""]]"#
                .as_bytes(),
        )
        .unwrap();

        zip.finish().unwrap();

        let collected = import_dictionary(&zip_path).expect("import_dictionary must succeed");
        assert_eq!(collected.summary.title, "TestDict");
        assert_eq!(collected.tag_list.len(), 1);
        assert_eq!(collected.kanji_list.len(), 1);
        assert_eq!(collected.kanji_meta_list.len(), 1);
        assert_eq!(collected.term_meta_list.len(), 1);
        assert_eq!(collected.term_list.len(), 1);

        let streamed_terms = AtomicUsize::new(0);
        let streamed_kanji = AtomicUsize::new(0);
        let summary = import_dictionary_streaming(&zip_path, |batch| {
            match batch {
                ImportBatch::Terms(t) => {
                    streamed_terms.fetch_add(t.len(), Ordering::Relaxed);
                }
                ImportBatch::Kanji(k) => {
                    streamed_kanji.fetch_add(k.len(), Ordering::Relaxed);
                }
                _ => {}
            }
            Ok(())
        })
        .expect("import_dictionary_streaming must succeed");
        assert_eq!(summary.title, "TestDict");
        assert_eq!(streamed_terms.load(Ordering::Relaxed), 1);
        assert_eq!(streamed_kanji.load(Ordering::Relaxed), 1);
    }
}
