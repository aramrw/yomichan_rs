use std::{cmp, sync::Arc};

use crate::{FastHashSet, FastIndexMap};

use serde::{Deserialize, Serialize};
use yomichan_importer::dictionary_database::TermSourceMatchType;

use crate::{
    backend::FindTermsDetails,
    database::DictionaryService,
    models::dictionary::{TermDictionaryEntry, TermSource},
    settings::core::ProfileOptions,
    translator::core::{FindTermsMode, FindTermsResult, Translator},
};

/// Maximum number of characters sliced from a byte offset during hover/offset lookups.
pub const DEFAULT_MAX_HOVER_SCAN_CHARS: usize = 48;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SearchSegment {
    pub text: String,
    pub entries: Vec<TermDictionaryEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SearchResult {
    pub segments: Vec<SearchSegment>,
    pub original_text: String,
}

/// Result returned by [`crate::Yomichan::search_at_offset`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OffsetSearchResult {
    /// UTF-8 byte offset where the lookup started (after snapping to a word/char boundary).
    pub start_byte: usize,
    /// The sliced substring scanned from `start_byte` (capped to [`DEFAULT_MAX_HOVER_SCAN_CHARS`]).
    pub query: String,
    /// The longest matching dictionary segment at `start_byte`, if any entries matched.
    pub segment: Option<SearchSegment>,
}

/// Safely slices `text` starting from the UTF-8 character containing `byte_offset`,
/// capped to `max_chars` characters for low-latency hover lookup.
///
/// Returns `(char_start_byte_offset, slice)` or `None` if `text` is empty or `byte_offset`
/// is out of bounds.
pub fn slice_from_byte_offset(
    text: &str,
    byte_offset: usize,
    max_chars: usize,
) -> Option<(usize, &str)> {
    if text.is_empty() || byte_offset >= text.len() {
        return None;
    }

    let mut char_start = 0;
    for (idx, _) in text.char_indices() {
        if idx <= byte_offset {
            char_start = idx;
        } else {
            break;
        }
    }

    let rest = &text[char_start..];
    let end = rest
        .char_indices()
        .nth(max_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(rest.len());

    Some((char_start, &rest[..end]))
}

fn is_cjk_or_kana(ch: char) -> bool {
    matches!(
        ch,
        '\u{3040}'..='\u{30FF}' // Hiragana & Katakana
            | '\u{31F0}'..='\u{31FF}'
            | '\u{3400}'..='\u{4DBF}' // CJK Ext A
            | '\u{4E00}'..='\u{9FFF}' // CJK Unified
            | '\u{AC00}'..='\u{D7AF}' // Hangul
            | '\u{F900}'..='\u{FAFF}' // CJK Compatibility
            | '\u{FF65}'..='\u{FF9F}' // Halfwidth Katakana
    )
}

/// Snaps a mid-word UTF-8 byte offset back to the start of the word for non-CJK
/// spaced-script words (e.g., hovering `'i'` in `"Die"` snaps to `'D'`), while preserving
/// exact character offsets for Japanese/Chinese/Korean scripts.
pub fn snap_byte_offset_to_word_start(text: &str, byte_offset: usize) -> usize {
    if text.is_empty() || byte_offset >= text.len() {
        return byte_offset;
    }

    let mut char_start = 0usize;
    for (idx, _) in text.char_indices() {
        if idx <= byte_offset {
            char_start = idx;
        } else {
            break;
        }
    }

    let Some(ch) = text[char_start..].chars().next() else {
        return char_start;
    };
    if !ch.is_alphanumeric() || is_cjk_or_kana(ch) {
        return char_start;
    }

    let mut word_start = char_start;
    for (idx, prev) in text[..char_start].char_indices().rev() {
        if prev.is_alphanumeric() && !is_cjk_or_kana(prev) {
            word_start = idx;
        } else {
            break;
        }
    }
    word_start
}

// (Implementation moved to lib.rs)

/// Represents one chunk of a parsed sentence, ready for display.
///
/// A `TermSearchResultsSegment` is a self-contained piece of the original input text.
/// It holds the text for that segment and, if it was successfully matched to one or more
/// dictionary entries, an `Option` containing the `TermSearchResults`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TermSearchResultsSegment {
    /// The text of this specific segment.
    pub text: String,
    /// The dictionary lookup results for this segment.
    /// - `Some(Arc<TermSearchResults>)` if the `text` was found in the dictionary.
    /// - `None` if the `text` is a passthrough (unrecognized) part of the original string.
    pub results: Option<Arc<TermSearchResults>>,
}

pub struct SentenceParser {}
impl SentenceParser {
    fn is_separated_prefix_only(entry: &TermDictionaryEntry) -> bool {
        !entry.inflection_rule_chain_candidates.is_empty()
            && entry
                .inflection_rule_chain_candidates
                .iter()
                .all(|cand| cand.inflection_rules.iter().any(|r| r.name == "separated prefix"))
    }

    fn is_separated_prefix_clause_end(after: &str, matched_span: &str) -> bool {
        let trimmed = after.trim_start();
        if trimmed.is_empty() {
            return true;
        }
        let first_char = trimmed.chars().next().unwrap();
        if matches!(
            first_char,
            ',' | '.' | '!' | '?' | ';' | ':' | '—' | '–' | ')' | ']' | '"' | '„' | '“'
                | '\n' | '\r'
        ) {
            return true;
        }
        let leading_word: String = trimmed
            .chars()
            .take_while(|c| c.is_alphabetic())
            .flat_map(char::to_lowercase)
            .collect();
        if matches!(
            leading_word.as_str(),
            "und" | "oder" | "aber" | "denn" | "sondern" | "weil" | "dass" | "daß" | "obwohl"
                | "wenn" | "als"
        ) {
            return true;
        }
        if leading_word == "zu" && !matched_span.ends_with(" zu") {
            return true;
        }
        false
    }

    fn push_unique_entries(
        out: &mut Vec<TermDictionaryEntry>,
        seen_entries: &mut FastHashSet<(String, String)>,
        entries: &[TermDictionaryEntry],
    ) {
        for entry in entries {
            if let (Some(headword), Some(definition)) =
                (entry.headwords.first(), entry.definitions.first())
            {
                let key = (headword.term.clone(), definition.id.clone());
                if seen_entries.insert(key) {
                    out.push(entry.clone());
                }
            }
        }
    }

    /// Parses the flat list of dictionary entries from `TermSearchResults`
    /// into a structured `Vec<TermSearchResultsSegment>` using a "longest match" algorithm.
    ///
    /// Separated-prefix verb matches are validated against the following clause boundary and
    /// attached to their leading verb token instead of fusing intervening words into one chip.
    ///
    /// # Arguments
    /// * `results` - The output from `TextScanner::_search_internal`.
    ///
    /// # Returns
    /// A vector of `TermSearchResultsSegment`s that represent the sentence, broken down
    pub fn parse_to_structured(results: TermSearchResults) -> Vec<SearchSegment> {
        if results.dictionary_entries.is_empty() {
            return vec![SearchSegment {
                text: results.sentence.text,
                entries: vec![],
            }];
        }

        let mut grouped_by_source = FastIndexMap::<String, Vec<TermDictionaryEntry>>::default();
        let mut separated_by_source = FastIndexMap::<String, Vec<TermDictionaryEntry>>::default();
        for entry in results.dictionary_entries {
            if let Some(source) = Self::find_primary_source(&entry) {
                let key = source.original_text.clone();
                if Self::is_separated_prefix_only(&entry) {
                    separated_by_source.entry(key).or_default().push(entry);
                } else {
                    grouped_by_source.entry(key).or_default().push(entry);
                }
            }
        }

        let sentence_text = &results.sentence.text;
        let mut parsed_sentence: Vec<SearchSegment> = Vec::new();
        let char_indices: Vec<(usize, char)> = sentence_text.char_indices().collect();
        let mut current_idx = 0;

        let mut match_keys: Vec<_> = grouped_by_source.keys().cloned().collect();
        match_keys.sort_by_key(|b| std::cmp::Reverse(b.len()));

        let collect_valid_separated = |remaining_text: &str, verb_token: &str| {
            let mut matched = Vec::new();
            for (sep_key, entries) in &separated_by_source {
                let Some((sep_verb, _)) = sep_key.split_once(' ') else {
                    continue;
                };
                if sep_verb == verb_token
                    && remaining_text.starts_with(sep_key.as_str())
                    && Self::is_separated_prefix_clause_end(
                        &remaining_text[sep_key.len()..],
                        sep_key,
                    )
                {
                    matched.extend(entries.iter().cloned());
                }
            }
            matched
        };

        while current_idx < char_indices.len() {
            let start_byte = char_indices[current_idx].0;
            let remaining_text = &sentence_text[start_byte..];

            let best_match = match_keys
                .iter()
                .find(|key| remaining_text.starts_with(*key));

            if let Some(found_key) = best_match {
                let entries_for_key = grouped_by_source.get(found_key).unwrap();
                let mut seen_entries = FastHashSet::default();
                let mut unique_entries = Vec::with_capacity(entries_for_key.len());
                Self::push_unique_entries(&mut unique_entries, &mut seen_entries, entries_for_key);

                let sep_entries = collect_valid_separated(remaining_text, found_key);
                if !sep_entries.is_empty() {
                    Self::push_unique_entries(&mut unique_entries, &mut seen_entries, &sep_entries);
                }

                parsed_sentence.push(SearchSegment {
                    text: found_key.clone(),
                    entries: unique_entries,
                });

                let chars_to_skip = found_key.chars().count();
                current_idx += chars_to_skip;
            } else if let Some(verb_word) = separated_by_source.keys().find_map(|sep_key| {
                let (verb, _) = sep_key.split_once(' ')?;
                (remaining_text.starts_with(sep_key.as_str())
                    && Self::is_separated_prefix_clause_end(
                        &remaining_text[sep_key.len()..],
                        sep_key,
                    ))
                .then_some(verb)
            }) {
                let sep_entries = collect_valid_separated(remaining_text, verb_word);
                let mut seen_entries = FastHashSet::default();
                let mut unique_entries = Vec::with_capacity(sep_entries.len());
                Self::push_unique_entries(&mut unique_entries, &mut seen_entries, &sep_entries);

                parsed_sentence.push(SearchSegment {
                    text: verb_word.to_string(),
                    entries: unique_entries,
                });

                current_idx += verb_word.chars().count();
            } else {
                let char_str = char_indices[current_idx].1.to_string();
                parsed_sentence.push(SearchSegment {
                    text: char_str,
                    entries: vec![],
                });
                current_idx += 1;
            }
        }

        parsed_sentence
    }

    /// Parses only the longest matching segment starting at byte 0 of `results.sentence.text`.
    pub fn parse_first_segment(results: TermSearchResults) -> Option<SearchSegment> {
        if results.dictionary_entries.is_empty() {
            return None;
        }

        let sentence_text = &results.sentence.text;
        let mut grouped_by_source = FastIndexMap::<String, Vec<TermDictionaryEntry>>::default();
        for entry in results.dictionary_entries {
            if let Some(source) = Self::find_primary_source(&entry) {
                if Self::is_separated_prefix_only(&entry) {
                    if !sentence_text.starts_with(source.original_text.as_str())
                        || !Self::is_separated_prefix_clause_end(
                            &sentence_text[source.original_text.len()..],
                            &source.original_text,
                        )
                    {
                        continue;
                    }
                }
                grouped_by_source
                    .entry(source.original_text.clone())
                    .or_default()
                    .push(entry);
            }
        }

        let best_key = grouped_by_source
            .keys()
            .filter(|key| sentence_text.starts_with(key.as_str()))
            .max_by_key(|key| key.len())?
            .clone();

        let entries_for_key = grouped_by_source.swap_remove(&best_key)?;
        let mut seen_entries = FastHashSet::default();
        let mut unique_entries = Vec::with_capacity(entries_for_key.len());
        Self::push_unique_entries(&mut unique_entries, &mut seen_entries, &entries_for_key);

        if unique_entries.is_empty() {
            return None;
        }

        Some(SearchSegment {
            text: best_key,
            entries: unique_entries,
        })
    }

    /// Helper to find the primary source text for a dictionary entry.
    /// Yomitan's data structure is complex, so we navigate it to find the
    /// `original_text` that this entry was found from.
    fn find_primary_source(entry: &TermDictionaryEntry) -> Option<&TermSource> {
        entry
            .headwords
            .iter()
            .find_map(|hw| hw.sources.iter().find(|s| s.is_primary))
    }
}

/// Represents the full sentence context for a search result.
///
/// * text the full unchanged string looked up
/// * offset: The character offset of the original search text within the full sentence text.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Sentence {
    pub text: String,
    pub offset: usize,
}

/// The final, structured result of a term search, containing all dictionary
/// entries found for a given term and the sentence context.
///
/// This struct is a container for the raw results from the backend `TextScanner`.
/// It holds a flat list of all `TermDictionaryEntry` items that were found for a
/// specific term within the original text.
///
/// The `SentenceParser` consumes this struct to produce the final, segmented
/// display output (`Vec<TermSearchResultsSegment>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TermSearchResults {
    /// A flat list of all dictionary entries that matched the searched term.
    ///
    /// This can include entries from multiple dictionaries and for various inflections
    /// of the term.
    pub dictionary_entries: Vec<TermDictionaryEntry>,
    /// The sentence context in which the search was performed.
    pub sentence: Sentence,
}

#[derive(thiserror::Error, Debug)]
pub enum BuildNoteError {
    #[error("current profile has no anki deck selected")]
    NoDeckSelected,
}

#[inline]
fn slice_up_to_chars(text: &str, max_chars: usize) -> &str {
    text.char_indices()
        .nth(max_chars)
        .map_or(text, |(idx, _)| &text[..idx])
}

/// Scans text to find dictionary terms and sentence context.
/// Inspired by [YomitanJS's TextScanner](https://github.com/yomidevs/yomitan/blob/2fc09f9b2d2f130ea18ae117be15f5683bc13440/ext/js/language/text-scanner.js#L33)
pub struct TextScanner {
    /// A mutable reference to the core translator engine.
    translator: Translator,

    /// The max number of characters to scan (initially).
    /// Corresponds to `_scanLength` in JS.
    scan_len: usize,

    /// How far back and forward to scan for sentence boundaries.
    /// Corresponds to `_sentenceScanExtent` in JS.
    sentence_scan_extent: usize,

    /// Whether a newline character should terminate a sentence.
    /// Corresponds to `_sentenceTerminateAtNewlines` in JS.
    sentence_terminate_at_newlines: bool,

    /// The match type to use for finding terms (e.g., exact or prefix).
    /// Corresponds to `_matchTypePrefix` in JS.
    match_type: TermSourceMatchType,
    // Note: The terminator/quote maps from JS can be added here later if needed.
    // For now, we can start with simpler sentence extraction logic.
}

impl TextScanner {
    /// Creates a new TextScanner with default or provided configuration.
    pub fn new(db: Arc<dyn DictionaryService>) -> Self {
        TextScanner {
            translator: Translator::new(db),
            scan_len: 20,
            sentence_scan_extent: 50,
            sentence_terminate_at_newlines: true,
            // Default to exact matching
            match_type: TermSourceMatchType::Exact,
        }
    }

    /// Clears cached database tag lookups inside the translator.
    pub(crate) fn clear_caches(&self) {
        self.translator.clear_dbtag_caches();
    }

    #[inline]
    fn effective_scan_len(&self, language: &str) -> usize {
        match language {
            "ja" | "zh" | "yue" | "ko" => self.scan_len,
            _ => self.scan_len.max(48),
        }
    }

    /// Scans only the beginning (offset 0) of `text` up to the effective scan length,
    /// avoiding full-sentence multi-offset scanning for single-word hover lookups.
    pub fn search_at_start(
        &self,
        text: &str,
        options: &ProfileOptions,
    ) -> Option<TermSearchResults> {
        let max_chars = self.effective_scan_len(options.general.language.as_str());
        let capped = slice_up_to_chars(text, max_chars);
        if capped.is_empty() {
            return None;
        }
        let find_result = self.find_term_dictionary_entries(capped, options)?;
        Some(TermSearchResults {
            dictionary_entries: find_result.dictionary_entries,
            sentence: Sentence {
                text: capped.to_string(),
                offset: 0,
            },
        })
    }

    /// Scans an entire sentence to find all possible dictionary terms within it.
    ///
    /// This method implements the core logic for the full-sentence analysis view.
    /// It uses language-specific strategies to find all potential terms.
    ///
    /// - For non-spaced languages (ja, zh, ko), it performs a "sliding window"
    ///   search from every character position.
    /// - For spaced languages, it optimizes by only starting a search from the
    ///   beginning of each word, while still preserving the full sentence context
    ///   for the parser.
    ///
    /// The final, flat list of all found dictionary entries is then returned,
    /// ready to be consumed by the `SentenceParser`.
    pub fn search_sentence(
        &self,
        sentence_text: &str,
        options: &ProfileOptions,
    ) -> Option<TermSearchResults> {
        let mut all_entries: Vec<TermDictionaryEntry> = Vec::new();
        let max_chars = self.effective_scan_len(options.general.language.as_str());

        // A helper closure to avoid duplicating the API call logic.
        let find_and_extend = |text_slice: &str, all_entries: &mut Vec<TermDictionaryEntry>| {
            if let Some(find_result) = self.find_term_dictionary_entries(text_slice, options) {
                all_entries.extend(find_result.dictionary_entries);
            }
        };

        // --- Core Logic Change ---
        // Use a language-specific scanning strategy.
        match options.general.language.as_str() {
            // For non-spaced languages, a search must be started from every position.
            "ja" | "zh" | "yue" | "ko" => {
                for (i, _) in sentence_text.char_indices() {
                    find_and_extend(
                        slice_up_to_chars(&sentence_text[i..], max_chars),
                        &mut all_entries,
                    );
                }
            }

            // For spaced languages, start a search at each word boundary (after whitespace or
            // punctuation like quotes/commas/parens) rather than mid-word.
            _ => {
                let mut last_char_was_sep = true;
                for (i, c) in sentence_text.char_indices() {
                    let is_sep =
                        c.is_whitespace() || (!c.is_alphanumeric() && c != '-' && c != '\'' && c != '’');
                    if !is_sep && last_char_was_sep {
                        find_and_extend(
                            slice_up_to_chars(&sentence_text[i..], max_chars),
                            &mut all_entries,
                        );
                    }
                    last_char_was_sep = is_sep;
                }
            }
        }

        // If no terms were found anywhere in the sentence, return None.
        if all_entries.is_empty() {
            return None;
        }

        // The input text IS the sentence. Construct the final result.
        // The `SentenceParser` will use this complete list to build the segmented view.
        Some(TermSearchResults {
            dictionary_entries: all_entries,
            sentence: Sentence {
                text: sentence_text.to_string(),
                offset: 0,
            },
        })
    }

    // --- Public API Method ---

    /// The main entry point for scanning text.
    /// Takes a full text block and a starting character position.
    ///
    /// # Arguments
    /// * `full_text` - The entire string to be scanned (e.g., a paragraph).
    /// * `start_position` - The character index in `full_text` where the scan should begin.
    /// * `options` - Search options, see [ProfileOptions].
    ///
    /// # Returns
    /// An option [TermSearchResults] containing the sorted dictionary entries and sentence context.
    pub fn _search_internal(
        &self,
        full_text: &str,
        start_position: usize,
        options: &ProfileOptions,
        search_entire_text: bool,
    ) -> Option<TermSearchResults> {
        // This method will orchestrate the calls to the private helpers below.
        // It's the public "do everything" function.

        // 1. Get the initial search text.
        let search_text_ref = self.get_text_source_content(full_text, start_position);
        if search_text_ref.is_empty() {
            return None;
        }
        let search_text = search_text_ref.to_string();
        // 2. Find the terms using the translator.
        let find_result = self.find_term_dictionary_entries(&search_text, options)?;

        if search_entire_text {
            return self.search_sentence(full_text, options);
        }

        let sentence = self.extract_sentence(
            full_text,
            start_position,
            find_result.original_text_length as usize,
        );
        Some(TermSearchResults {
            dictionary_entries: find_result.dictionary_entries,
            sentence,
        })
    }

    /// Gets the initial chunk of text to be searched.
    fn get_text_source_content<'b>(&self, full_text: &'b str, start_position: usize) -> &'b str {
        // you cannot just index into the string with "start_position",
        // as that's a character index, not a byte index.
        // `char_indices()` gives an iterator of `(byte_index, char)`.

        // find the starting byte index that corresponds to the `start_position` character index.
        // skip to the desired character and then take its byte index.
        let start_byte = match full_text.char_indices().nth(start_position) {
            Some((byte_index, _)) => byte_index,
            // If start_position is out of bounds, there's no text to scan. Return an empty slice.
            None => return "",
        };

        // now, find the ending byte index. we start iterating from our `start_position`
        // and go forward `self.scan_len` characters.
        let end_byte = match full_text
            .char_indices()
            .skip(start_position)
            .nth(self.scan_len)
        {
            // If we find the character at that position, its byte index is our end boundary.
            Some((byte_index, _)) => byte_index,
            // If `nth()` returns `None`, it means the scan length goes past the end
            // of the string. In that case, the end boundary is simply the total length of the string.
            None => full_text.len(),
        };

        // Safely slice the string using the calculated byte indices.
        &full_text[start_byte..end_byte]
    }

    /// Calls the core translator to find dictionary entries.
    fn find_term_dictionary_entries(
        &self,
        search_text: &str,
        options: &ProfileOptions,
    ) -> Option<FindTermsResult> {
        let mut details = FindTermsDetails::default();

        // 2. Conditionally set the `match_type`, just like the JS code.
        //    We use the `match_type` from our scanner's configuration.
        //    `_get_translator_find_terms_options` will handle the case where it's None.
        if self.match_type == TermSourceMatchType::Prefix {
            details.match_type = Some(TermSourceMatchType::Prefix);
        }
        // Note: If more scanner-specific overrides are needed in the future (like deinflection toggles),
        // you would set them on `details` here.

        // 3. use `FindTermsMode::Group` as a sensible default for this kind of scanning.
        //    This is because most users would want frequencies and pronunciations to be included.
        const MODE: FindTermsMode = FindTermsMode::Group;

        let find_terms_options =
            Translator::_get_translator_find_terms_options(MODE, &details, options);

        let find_result = self
            .translator
            .find_terms(MODE, search_text, &find_terms_options);

        // 6. Check if any dictionary entries were found and return an Option.
        if find_result.dictionary_entries.is_empty() {
            None
        } else {
            Some(find_result)
        }
    }

    /// Extracts the full sentence surrounding the found term.
    /// Mirrors `extractSentence` in yomitan.
    ///
    /// # Arguments
    /// * start_position: The character index where the scan started.
    /// * parsed_length: The number of characters that were parsed.
    fn extract_sentence(
        &self,
        full_text: &str,
        start_position: usize,
        parsed_length: usize,
    ) -> Sentence {
        // establish a wide "Context Window" around the parsed text
        // This mirrors the JS `setStartOffset` and `setEndOffset` logic.

        // Calculate the start of our context window by scanning backwards.
        let context_start_char = start_position.saturating_sub(self.sentence_scan_extent);

        // Calculate the end of the anchor text (the text that was actually parsed).
        let parsed_end_char = start_position + parsed_length;

        // Calculate the end of our context window by scanning forwards.
        let context_end_char = cmp::min(
            full_text.chars().count(),
            parsed_end_char + self.sentence_scan_extent,
        );

        // Scan backwards from the anchor to find the true sentence start
        // We start looking for a terminator from the character just before our anchor.
        let mut sentence_start_char = start_position;
        // We create an iterator for the characters *before* the anchor, within our context window.
        for (i, c) in full_text
            .char_indices()
            .rev()
            .skip(full_text.chars().count() - start_position)
        {
            // Stop if we go past our context window's boundary.
            if i < context_start_char {
                break;
            }

            // Check for terminators. In JS, this is `terminatorMap.get(c)`.
            if ".!?。？！\n".contains(c) && self.sentence_terminate_at_newlines {
                // The sentence starts *after* the terminator.
                // We use the character index `i` and add 1 to get the start.
                sentence_start_char = full_text[..i].chars().count() + 1;
                break;
            }
        }
        // If no terminator was found, the sentence start is the start of our context window.
        sentence_start_char = cmp::max(context_start_char, sentence_start_char);

        // --- Phase 3: Scan forwards from the anchor to find the true sentence end ---

        let mut sentence_end_char = parsed_end_char;
        // Create an iterator for the characters *after* the anchor.
        for (i, c) in full_text.char_indices().skip(parsed_end_char) {
            // Stop if we go past our context window's boundary.
            if i >= context_end_char {
                break;
            }

            if ".!?。？！\n".contains(c) && self.sentence_terminate_at_newlines {
                // The sentence ends *at* the terminator (inclusive).
                sentence_end_char = full_text[..i].chars().count() + 1;
                break;
            }
        }
        // If no terminator was found, the sentence end is the end of our context window.
        sentence_end_char = cmp::min(context_end_char, sentence_end_char);

        // --- Phase 4: Create the sentence slice and trim whitespace (JS `_isWhitespace` loops) ---

        // Get the byte indices for our character-based start and end.
        let sentence_start_byte = full_text
            .char_indices()
            .nth(sentence_start_char)
            .map_or(0, |(b, _)| b);
        let sentence_end_byte = full_text
            .char_indices()
            .nth(sentence_end_char)
            .map_or(full_text.len(), |(b, _)| b);

        let sentence_slice = &full_text[sentence_start_byte..sentence_end_byte];
        let trimmed_sentence = sentence_slice.trim();

        // --- Phase 5: Calculate the final offset ---
        // The offset is the number of characters from the start of the *trimmed* sentence
        // to the start of our original search position.

        // First, find how many characters were trimmed from the start.
        let leading_whitespace_len = sentence_slice.len() - sentence_slice.trim_start().len();
        let leading_whitespace_chars = sentence_slice[..leading_whitespace_len].chars().count();

        // The offset is the original start position minus the start of the (untrimmed) sentence,
        // adjusted for any whitespace we trimmed from the front.
        let offset = start_position
            .saturating_sub(sentence_start_char)
            .saturating_sub(leading_whitespace_chars);

        // --- Phase 6: Assemble and return the final Sentence struct ---
        Sentence {
            text: trimmed_sentence.to_string(),
            offset,
        }
    }
}

#[cfg(test)]
mod textscanner {
    use super::{
        slice_from_byte_offset, slice_up_to_chars, snap_byte_offset_to_word_start, Sentence,
        SentenceParser, TermSearchResults,
    };
    use crate::models::dictionary::{TermDefinition, TermDictionaryEntry, TermHeadword, TermSource};
    use crate::utils::test_utils::{self, YCD};
    use std::{fs::OpenOptions, io::Write};
    use yomichan_importer::dictionary_database::{TermSourceMatchSource, TermSourceMatchType};

    #[test]
    fn slice_up_to_chars_respects_char_boundaries() {
        assert_eq!(slice_up_to_chars("hello", 3), "hel");
        assert_eq!(slice_up_to_chars("hello", 10), "hello");
        assert_eq!(slice_up_to_chars("日本語テスト", 3), "日本語");
        assert_eq!(slice_up_to_chars("日本語", 0), "");
    }

    fn dummy_entry(original_text: &str, term: &str, def_id: &str) -> TermDictionaryEntry {
        TermDictionaryEntry {
            entry_type: TermSourceMatchSource::Term,
            is_primary: true,
            text_processor_rule_chain_candidates: vec![],
            inflection_rule_chain_candidates: vec![],
            score: 0,
            frequency_order: 0,
            dictionary_alias: "TestDict".to_string(),
            dictionary_index: 0,
            source_term_exact_match_count: 1,
            match_primary_reading: true,
            max_original_text_length: original_text.len(),
            headwords: vec![TermHeadword {
                index: 0,
                term: term.to_string(),
                reading: String::new(),
                sources: vec![TermSource {
                    original_text: original_text.to_string(),
                    transformed_text: original_text.to_string(),
                    deinflected_text: term.to_string(),
                    match_type: TermSourceMatchType::Exact,
                    match_source: TermSourceMatchSource::Term,
                    is_primary: true,
                }],
                tags: vec![],
                word_classes: vec![],
            }],
            definitions: vec![TermDefinition {
                id: def_id.to_string(),
                index: 0,
                headword_indices: vec![0],
                dictionary: "TestDict".to_string(),
                dictionary_index: 0,
                dictionary_alias: "TestDict".to_string(),
                score: 0,
                frequency_order: 0,
                sequences: vec![],
                is_primary: true,
                tags: vec![],
                entries: vec![],
            }],
            pronunciations: vec![],
            frequencies: vec![],
        }
    }

    #[test]
    fn parse_first_segment_picks_longest_prefix_and_dedups() {
        let results = TermSearchResults {
            dictionary_entries: vec![
                dummy_entry("日本", "日本", "d1"),
                dummy_entry("日本語", "日本語", "d2"),
                dummy_entry("日本語", "日本語", "d2"),
                dummy_entry("日本語", "日本語", "d3"),
                dummy_entry("本語", "本語", "d4"),
            ],
            sentence: Sentence {
                text: "日本語テスト".to_string(),
                offset: 0,
            },
        };
        let seg = SentenceParser::parse_first_segment(results).expect("expected segment");
        assert_eq!(seg.text, "日本語");
        assert_eq!(seg.entries.len(), 2);
        assert_eq!(seg.entries[0].definitions[0].id, "d2");
        assert_eq!(seg.entries[1].definitions[0].id, "d3");
    }

    fn dummy_separated_prefix_entry(
        original_text: &str,
        term: &str,
        def_id: &str,
    ) -> TermDictionaryEntry {
        use deinflector::transformer::{
            InflectionRule, InflectionRuleChainCandidate, InflectionSource,
        };
        let mut entry = dummy_entry(original_text, term, def_id);
        entry.inflection_rule_chain_candidates = vec![InflectionRuleChainCandidate {
            source: InflectionSource::Algorithm,
            inflection_rules: vec![InflectionRule {
                name: "separated prefix".to_string(),
                description: None,
            }],
        }];
        entry
    }

    #[test]
    fn parse_to_structured_keeps_inner_words_clickable_for_separated_prefix() {
        let results = TermSearchResults {
            dictionary_entries: vec![
                dummy_entry("Ich", "ich", "d_ich"),
                dummy_entry("mache", "machen", "d_machen"),
                dummy_separated_prefix_entry("mache die Tür auf", "aufmachen", "d_aufmachen"),
                dummy_entry("die", "der", "d_die"),
                dummy_entry("Tür", "Tür", "d_tur"),
                dummy_entry("auf", "auf", "d_auf"),
            ],
            sentence: Sentence {
                text: "Ich mache die Tür auf.".to_string(),
                offset: 0,
            },
        };

        let segments = SentenceParser::parse_to_structured(results);
        let texts: Vec<&str> = segments.iter().map(|s| s.text.as_str()).collect();
        assert!(texts.contains(&"Ich"));
        assert!(texts.contains(&"mache"));
        assert!(texts.contains(&"die"));
        assert!(texts.contains(&"Tür"));
        assert!(texts.contains(&"auf"));
        assert!(!texts.iter().any(|t| *t == "mache die Tür auf"));

        let mache_seg = segments.iter().find(|s| s.text == "mache").unwrap();
        let mache_terms: Vec<&str> = mache_seg
            .entries
            .iter()
            .filter_map(|e| e.headwords.first().map(|h| h.term.as_str()))
            .collect();
        assert!(mache_terms.contains(&"machen"));
        assert!(mache_terms.contains(&"aufmachen"));
    }

    #[test]
    fn parse_to_structured_and_first_segment_reject_mid_phrase_separated_prefix() {
        let make_results = || TermSearchResults {
            dictionary_entries: vec![
                dummy_entry("habe", "haben", "d_haben"),
                dummy_separated_prefix_entry("habe mich zu", "zuhaben", "d_zuhaben"),
                dummy_entry("mich", "ich", "d_mich"),
                dummy_entry("zu", "zu", "d_zu"),
                dummy_entry("treffen", "treffen", "d_treffen"),
            ],
            sentence: Sentence {
                text: "habe mich zu treffen.".to_string(),
                offset: 0,
            },
        };

        let segments = SentenceParser::parse_to_structured(make_results());
        let habe_seg = segments.iter().find(|s| s.text == "habe").unwrap();
        let habe_terms: Vec<&str> = habe_seg
            .entries
            .iter()
            .filter_map(|e| e.headwords.first().map(|h| h.term.as_str()))
            .collect();
        assert_eq!(habe_terms, vec!["haben"]);

        let first = SentenceParser::parse_first_segment(make_results()).expect("expected segment");
        assert_eq!(first.text, "habe");
        assert_eq!(first.entries[0].headwords[0].term, "haben");
    }

    #[test]
    fn slice_snaps_mid_utf8_char_and_bounds() {
        let s = "日本語テスト";
        assert_eq!(slice_from_byte_offset(s, 0, 48), Some((0, "日本語テスト")));
        assert_eq!(slice_from_byte_offset(s, 1, 48), Some((0, "日本語テスト")));
        assert_eq!(slice_from_byte_offset(s, 4, 48), Some((3, "本語テスト")));
        assert_eq!(slice_from_byte_offset(s, 6, 48), Some((6, "語テスト")));
        assert_eq!(slice_from_byte_offset(s, s.len(), 48), None);
        assert_eq!(slice_from_byte_offset("", 0, 48), None);
    }

    #[test]
    fn slice_caps_length_to_max_chars() {
        let long = "あ".repeat(100);
        let (start, slice) = slice_from_byte_offset(&long, 0, 48).expect("valid slice");
        assert_eq!(start, 0);
        assert_eq!(slice.chars().count(), 48);
    }

    #[test]
    fn snaps_latin_mid_word_hover_to_word_start_only() {
        let de = "Die erste Ebene zu bewältigen.";
        assert_eq!(snap_byte_offset_to_word_start(de, 1), 0);
        assert_eq!(snap_byte_offset_to_word_start(de, 2), 0);
        let b_idx = de.find("bewältigen").unwrap();
        let l_idx = de.find("ltigen").unwrap();
        assert_eq!(snap_byte_offset_to_word_start(de, l_idx), b_idx);

        let ja = "食べる";
        assert_eq!(snap_byte_offset_to_word_start(ja, 3), 3);
    }

    #[test]
    fn search_dbg() {
        let ycd = &YCD;
        ycd.set_language("es").unwrap();
        let sentence = "bueno";
        let res = ycd.search(sentence);
        if res.is_err() {
            panic!("{sentence} didnt match any terms from the database");
        }
        dbg!(res);
    }

    #[ignore]
    #[test]
    fn search() {
        let ycd = &YCD;
        ycd.set_language("ja").unwrap();
        let res = ycd.search("晩餐");
        let Ok(res) = res else {
            panic!("search test failed");
        };
        // for segment in &res {
        //     let Some(results) = &segment.results else {
        //         continue;
        //     };
        //     let entries = &results.dictionary_entries;
        //     for entry in entries {
        //         let defs = &entry.definitions;
        //         for def in defs {
        //             let gloss = def.entries.clone();
        //             for content in gloss.iter() {
        //                 let path = test_utils::TEST_PATHS
        //                     .tests_dir
        //                     .join("search")
        //                     .with_extension("json");
        //                 let mut file = OpenOptions::new()
        //                     .append(true)
        //                     .create(true)
        //                     .open(path)
        //                     .unwrap();
        //                 file.write_all(content.plain_text.as_bytes()).unwrap();
        //             }
        //         }
        //     }
        // }
    }
}

#[cfg(test)]
mod dbtests {
    use crate::{utils::test_utils, Yomichan};
    use std::fs::remove_dir_all;
    //use tracing_test::traced_test;

    #[test]
    #[ignore]
    /// Initializes the repo's yomichan database with specified dicts.
    fn init_db() {
        let _ = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::INFO)
            .with_test_writer()
            .try_init();

        tracing::info!("🚀 Test init_db started");

        // Start profiling
        #[cfg(feature = "pprof")]
        let guard = pprof::ProfilerGuard::new(100).unwrap();

        let td = &*test_utils::TEST_PATHS.tests_dir;
        let yomichan_rs_folder = td.join("yomichan_rs");
        if yomichan_rs_folder.exists() {
            remove_dir_all(yomichan_rs_folder).unwrap();
        }
        let tdcs = &*test_utils::TEST_PATHS.test_dicts_dir;
        let ycd = Yomichan::new(td).unwrap();
        let paths = [
            tdcs.join("kotobankesjp"),
            tdcs.join("wty-es-en"),
            //tdcs.join("daijirin_dyb.zip"),
        ];

        // remove any non-existant paths
        // use any dictionary you want without breaking upstream
        let paths = paths
            .into_iter()
            .enumerate()
            .filter_map(|(_i, path)| match path.exists() {
                true => path.into(),
                false => {
                    println!(
                        "[skipped] {:#?}",
                        path.file_name().expect("path has no file name")
                    );
                    None
                }
            })
            .collect::<Vec<_>>();
        if paths.is_empty() {
            panic!("you don't have any dictionaries in tests/dictionaries");
        }

        match ycd.import_dictionaries(&paths) {
            Ok(_) => {}
            Err(e) => {
                let db_path = td.join("db.ycd");
                if db_path.exists() && db_path.is_file() {
                    if let Some(ext) = db_path.extension() {
                        if ext == "ycd" {
                            std::fs::remove_file(db_path).unwrap();
                        }
                    }
                }
                panic!("failed init_db test: {e}");
            }
        }

        // Finish profiling and generate flamegraph
        #[cfg(feature = "pprof")]
        if let Ok(report) = guard.report().build() {
            let file = std::fs::File::create("flamegraph.svg").unwrap();
            report.flamegraph(file).unwrap();
            tracing::info!("🔥 Flamegraph generated: flamegraph.svg");
        };
    }
}
