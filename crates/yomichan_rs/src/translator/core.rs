use crate::translator::regex_util::apply_text_replacement;
use crate::translator::{
    internal_types::{
        DatabaseDeinflection, DictionaryEntryGroup, FindInternalTermsResult,
        InternalTermDictionaryEntry, TextCache, TextProcessorRuleChainCandidate,
        VariantAndTextProcessorRuleChainCandidatesMap,
    },
    types::{
        FindKanjiDictionary, FindTermDictionary, FindTermDictionaryMap, FindTermsMatchType,
        FindTermsOptions, FindTermsSortOrder,
    },
};
use crate::{
    backend::FindTermsDetails,
    database::{
        dictionary_database::{DatabaseMetaMatchType, DictionarySet},
        DatabaseTag, DatabaseTermMeta, DictionaryService, GenericQueryRequest, QueryType,
        TermExactQueryRequest,
    },
    models::dictionary::{
        TermDefinition, TermDictionaryEntry, TermFrequency, TermHeadword, TermPronunciation,
        TermSource,
    },
    settings::core::{
        DictionaryOptions, GeneralOptions, ProfileOptions, ScanningOptions, SearchResolution,
        TranslationOptions, TranslationTextReplacementGroup, TranslationTextReplacementOptions,
    },
};

macro_rules! iter_type_to_iter_variant {
    ($v:expr, $variant:path) => {
        $v.into_iter().map(|item| $variant(item))
    };
}

macro_rules! iter_variant_to_iter_type {
    ($v:expr, $variant:path) => {
        $v.into_iter()
            .filter_map(|item| {
                if let $variant(inner) = item {
                    Some(inner)
                } else {
                    None
                }
            })
            .collect()
    };
}

use deinflector::transformer::{
    InflectionRuleChainCandidate, InflectionSource, InternalInflectionRuleChainCandidate,
};
use deinflector::{
    descriptors::PreAndPostProcessorsWithId,
    ja::japanese::is_code_point_japanese,
    language_d::{
        FindTermsTextReplacement, FindTermsTextReplacements, LanguageAndProcessors,
        LanguageAndReadingNormalizer, ReadingNormalizer, TextProcessor, TextProcessorSetting,
        TextProcessorWithId,
    },
    languages::{get_all_language_reading_normalizers, get_all_language_text_processors},
    multi_language_transformer::MultiLanguageTransformer,
    transformer::{LanguageTransformer, TransformedText},
    zh::chinese::is_code_point_chinese,
};
use derive_more::From;
use fancy_regex::Regex;
use yomichanrs_importer::{
    dictionary_data::{GenericFreqData, TermMetaFreqDataMatchType, TermMetaModeType, VecNumOrNum},
    dictionary_database::{
        DictionaryTag, PhoneticTranscription, PitchAccent, Pronunciation, TermEntry,
        TermPronunciationMatchType, TermSourceMatchSource, TermSourceMatchType,
    },
    structured_content::{
        TermGlossaryContentGroup, TermGlossaryDeinflection, TermGlossaryGroupType,
    },
};
use crate::{FastHashMap, FastHashSet, FastIndexMap, FastIndexSet};
use compact_str::CompactString;
use indexmap::IndexSet;
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use std::{
    cmp::Ordering,
    collections::VecDeque,
    hash::Hash,
    sync::{Arc, LazyLock},
};

use parking_lot::RwLock;

/// class which finds term and kanji dictionary entries for text.
pub struct Translator {
    pub db: Arc<dyn DictionaryService>,
    pub mlt: MultiLanguageTransformer,
    pub tag_cache: RwLock<FastIndexMap<String, TagCache>>,
    pub number_regex: &'static Regex,
    pub text_processors: TextProcessorMap,
    pub reading_normalizers: ReadingNormalizerMap,
}

static TRANSLATOR_NUMBER_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[+-]?(\d+(\.\d*)?|\.\d+)([eE][+-]?\d+)?").unwrap());

impl Translator {
    pub fn new(db: Arc<dyn DictionaryService>) -> Self {
        let mut translator = Self::init(db);
        translator.prepare();
        translator
    }
    fn init(db: Arc<dyn DictionaryService>) -> Self {
        Self {
            db,
            mlt: MultiLanguageTransformer::default(),
            tag_cache: RwLock::new(FastIndexMap::default()),
            number_regex: &*TRANSLATOR_NUMBER_REGEX,
            text_processors: FastIndexMap::default(),
            reading_normalizers: FastIndexMap::default(),
        }
    }
    /// Initializes the instance for use.
    /// The public API should not be used until this function has been called.
    /// fn new() will call it automatically,
    /// if something needs to be done before call .init() -> work -> .prepare();
    fn prepare(&mut self) {
        let language_processors = get_all_language_text_processors();
        for processor in language_processors {
            let LanguageAndProcessors { iso, pre, post } = processor;
            let pre_and_post_processors = PreAndPostProcessorsWithId { pre, post };
            self.text_processors.insert(iso, pre_and_post_processors);
        }
        let reading_normalizers = get_all_language_reading_normalizers();
        for normalizer in reading_normalizers {
            let LanguageAndReadingNormalizer {
                iso,
                reading_normalizer,
            } = normalizer;
            self.reading_normalizers.insert(iso, reading_normalizer);
        }
    }
    /// Clears the database tag cache.
    /// This should be called if the database is changed.
    pub(crate) fn clear_dbtag_caches(&self) {
        self.tag_cache.write().clear();
    }
    /// Finds term definitions for the given text.
    ///
    /// This function operates asynchronously.
    ///
    /// # Parameters
    ///
    /// `mode`: The [FindTermsMode] determines the format of the resulting array.
    /// Must be one of: `Group`, `Merge`, `Split`, or `Simple`.
    ///
    ///  `text`: The `&str` text to find terms for.
    ///
    ///  `options`: A reference to `FindTermsOptions`, a struct describing settings
    ///   for the lookup.
    ///
    /// # Returns
    ///
    /// A `Result` which, upon success, yields a struct containing:
    ///  `dictionary_entries`: A `Vec<TermDictionaryEntry>` with the found terms.
    ///  `original_text_length`: The `usize` length of the original source text.
    ///
    /// # Errors
    ///
    /// Returns an error if the term lookup process fails for any reason.
    pub fn find_terms(
        &self,
        mode: FindTermsMode,
        text: &str,
        opts: &FindTermsOptions,
    ) -> FindTermsResult {
        //dbg!(text, mode, opts);
        let mut text = text.to_string();
        let FindTermsOptions {
            enabled_dictionary_map,
            exclude_dictionary_definitions,
            sort_frequency_dictionary,
            sort_frequency_dictionary_order,
            language,
            primary_reading,
            ..
        } = opts;

        let mut tag_aggregator = TranslatorTagAggregator::default();
        let FindInternalTermsResult {
            mut dictionary_entries,
            original_text_length,
        } = self.find_terms_internal(&mut text, opts, &mut tag_aggregator, primary_reading);
        // dbg!(&dictionary_entries.len());
        match mode {
            FindTermsMode::Group => {
                dictionary_entries = self._group_dictionary_entries_by_headword(
                    language,
                    &dictionary_entries,
                    &mut tag_aggregator,
                    primary_reading,
                )
            }
            FindTermsMode::Merge => {
                dictionary_entries = self._get_related_dictionary_entries(
                    &dictionary_entries,
                    opts,
                    &mut tag_aggregator,
                )
            }
            _ => {}
        }
        if let Some(exclude_dictionary_definitions) = exclude_dictionary_definitions {
            Translator::_remove_excluded_definitions(
                &mut dictionary_entries,
                exclude_dictionary_definitions,
            );
        }
        match mode != FindTermsMode::Simple {
            true => {
                self._add_term_meta(
                    &mut dictionary_entries,
                    enabled_dictionary_map,
                    &mut tag_aggregator,
                );
                self._expand_tag_groups_and_group(&mut tag_aggregator.get_tag_expansion_targets());
            }
            // this is most likely incorrect because of references
            false => {
                if let Some(sort_frequency_dictionary) = sort_frequency_dictionary {
                    let mut sort_dictionary_map: TermEnabledDictionaryMap =
                        FastIndexMap::default();
                    let value = enabled_dictionary_map.get(sort_frequency_dictionary);
                    // in js the values inside the map (sort_frequency_dictionary & value)
                    // return mutable references with .get(),
                    // if _add_term_meta updates these, it's updating clones in rust
                    // sort_dictionary_map might need
                    // to hold mutable refs since it doesnt get used after this block
                    //
                    // if this is true, don't use the TermEnabledDictionaryMap type,
                    // as it holds owned values
                    if let Some(value) = value {
                        sort_dictionary_map
                            .insert(sort_frequency_dictionary.clone(), value.clone());
                    }
                    self._add_term_meta(
                        &mut dictionary_entries,
                        &sort_dictionary_map,
                        &mut tag_aggregator,
                    );
                }
            }
        }

        if let Some(sort_frequency_dictionary) = sort_frequency_dictionary {
            Translator::_update_sort_frequencies(
                &mut dictionary_entries,
                sort_frequency_dictionary,
                *sort_frequency_dictionary_order == FindTermsSortOrder::Ascending,
            );
        }
        if dictionary_entries.len() > 1 {
            self._sort_term_dictionary_entries(&mut dictionary_entries);
        }

        dictionary_entries.iter_mut().for_each(|entry| {
            let definitions = &mut entry.definitions;
            Translator::_flag_redundant_definition_tags(definitions);
            if definitions.len() > 1 {
                Translator::_sort_term_dictionary_entry_definitions_mut(definitions);
            }

            // Frequencies part
            if entry.frequencies.len() > 1 {
                Translator::_sort_term_dictionary_entry_simple_data_mut(&mut entry.frequencies);
            }

            if entry.pronunciations.len() > 1 {
                Translator::_sort_term_dictionary_entry_simple_data_mut(&mut entry.pronunciations);
            }
        });
        let with_user_facing_inflections =
            self._add_user_facing_inflections(language, dictionary_entries);

        FindTermsResult {
            dictionary_entries: with_user_facing_inflections,
            original_text_length,
        }
    }

    /// Creates an options object for use with `Translator.findTerms`.
    pub fn _get_translator_find_terms_options(
        mode: FindTermsMode,
        details: &FindTermsDetails,
        opts: &ProfileOptions,
    ) -> FindTermsOptions {
        let FindTermsDetails {
            mut match_type,
            mut deinflect,
            mut primary_reading,
        } = details.clone();
        if match_type.is_none() {
            match_type = Some(FindTermsMatchType::Exact);
        }
        if deinflect.is_none() {
            deinflect = Some(true);
        }
        if primary_reading.is_none() {
            primary_reading = Some("".to_string());
        }

        let mut enabled_dictionary_map = Self::_get_translator_enabled_dictionary_map(opts);
        let ProfileOptions {
            general:
                GeneralOptions {
                    main_dictionary,
                    sort_frequency_dictionary,
                    sort_frequency_dictionary_order,
                    language,
                    ..
                },
            scanning: ScanningOptions { alphanumeric, .. },
            translation:
                TranslationOptions {
                    text_replacements: text_replacements_opts,
                    search_resolution,
                    ..
                },
            ..
        } = opts;

        let text_replacements = Self::_get_translator_text_replacements(text_replacements_opts);
        let mut exclude_dictionary_definitions: Option<FastIndexSet<String>> = None;
        if mode == FindTermsMode::Merge && !enabled_dictionary_map.contains_key(main_dictionary) {
            let new = FindTermDictionary {
                index: enabled_dictionary_map.len(),
                alias: main_dictionary.to_string(),
                allow_secondary_searches: false,
                parts_of_speech_filter: true,
                use_deinflections: true,
            };
            enabled_dictionary_map.insert(main_dictionary.clone(), new);
            exclude_dictionary_definitions = Some(FastIndexSet::default());
            // safe
            exclude_dictionary_definitions
                .as_mut()
                .unwrap()
                .insert(main_dictionary.clone());
        }
        FindTermsOptions {
            match_type: match_type.unwrap(),
            deinflect: deinflect.unwrap(),
            primary_reading: primary_reading.unwrap(),
            main_dictionary: main_dictionary.to_string(),
            sort_frequency_dictionary: sort_frequency_dictionary.clone(),
            sort_frequency_dictionary_order: *sort_frequency_dictionary_order,
            remove_non_japanese_characters: !*alphanumeric,
            text_replacements: text_replacements.clone().into(),
            enabled_dictionary_map,
            exclude_dictionary_definitions: exclude_dictionary_definitions.clone(),
            search_resolution: *search_resolution,
            language: language.to_string(),
        }
    }

    fn _get_translator_enabled_dictionary_map(opts: &ProfileOptions) -> TermEnabledDictionaryMap {
        let mut enabled_dictionary_map: TermEnabledDictionaryMap = FastIndexMap::default();
        for (_, dictionary) in &opts.dictionaries {
            if !dictionary.enabled {
                continue;
            }
            let DictionaryOptions {
                name,
                alias,
                allow_secondary_searches,
                parts_of_speech_filter,
                use_deinflections,
                ..
            } = dictionary;
            let new = FindTermDictionary {
                index: enabled_dictionary_map.len(),
                alias: alias.clone(),
                allow_secondary_searches: *allow_secondary_searches,
                parts_of_speech_filter: *parts_of_speech_filter,
                use_deinflections: *use_deinflections,
            };
            enabled_dictionary_map.insert(name.clone(), new);
        }
        enabled_dictionary_map
    }

    fn _get_translator_text_replacements(
        text_replacements_options: &TranslationTextReplacementOptions,
    ) -> VecDeque<Option<Vec<FindTermsTextReplacement>>> {
        let mut text_replacements = VecDeque::new();
        for group in &text_replacements_options.groups {
            let mut text_replacement_entries: Vec<FindTermsTextReplacement> = vec![];
            for TranslationTextReplacementGroup {
                pattern,
                ignore_case,
                replacement,
                ..
            } in group
            {
                let re_pattern = if *ignore_case {
                    format!("(?i){pattern}")
                } else {
                    pattern.to_string()
                };
                let Ok(pattern_regex) = Regex::new(&re_pattern) else {
                    // invalid pattern
                    continue;
                };
                let new = FindTermsTextReplacement {
                    pattern: pattern_regex,
                    replacement: replacement.to_string(),
                    is_global: true,
                };
                text_replacement_entries.push(new);
            }
            if !text_replacement_entries.is_empty() {
                text_replacements.push_back(Some(text_replacement_entries));
            }
        }
        if !text_replacements.is_empty() || text_replacements_options.search_original {
            text_replacements.push_front(None);
        }
        text_replacements
    }

    fn _add_user_facing_inflections(
        &self,
        language: &str,
        dictionary_entries: Vec<InternalTermDictionaryEntry>,
    ) -> Vec<TermDictionaryEntry> {
        let mut result: Vec<TermDictionaryEntry> = Vec::with_capacity(dictionary_entries.len());

        for dictionary_entry in dictionary_entries {
            let expanded_chains: Vec<InflectionRuleChainCandidate> = dictionary_entry
                .inflection_rule_chain_candidates
                .iter()
                .map(|original_candidate| {
                    let inflection_rules = &original_candidate.inflection_rules;
                    let new_rules = self
                        .mlt
                        .get_user_facing_inflection_rules(language, inflection_rules);

                    InflectionRuleChainCandidate {
                        source: original_candidate.source,
                        inflection_rules: new_rules,
                    }
                })
                .collect();

            let InternalTermDictionaryEntry {
                entry_type,
                is_primary,
                text_processor_rule_chain_candidates,
                inflection_rule_chain_candidates: _,
                score,
                frequency_order,
                dictionary_alias,
                dictionary_index,
                source_term_exact_match_count,
                match_primary_reading,
                max_original_text_length,
                headwords,
                definitions,
                pronunciations,
                frequencies,
            } = dictionary_entry;

            // Make the InternalTermDictionaryEntry into a TermDictionaryEntry
            // only replacing its inflectionRuleChainCandidates.
            let new_entry = TermDictionaryEntry {
                entry_type,
                is_primary,
                text_processor_rule_chain_candidates,
                inflection_rule_chain_candidates: expanded_chains,
                score,
                frequency_order,
                dictionary_alias,
                dictionary_index,
                source_term_exact_match_count,
                match_primary_reading,
                max_original_text_length,
                headwords,
                definitions,
                pronunciations,
                frequencies,
            };
            result.push(new_entry);
        }

        result
    }

    /// Sorts a slice of items implementing `IsTermType` in place.
    ///
    /// This function is intended for lists containing only
    /// [TermFrequency] or [TermPronunciation]
    /// variants of `TermType`
    /// (or other types that correctly implement `IsTermType` for these fields).
    ///
    /// Sorting criteria (all ascending):
    /// 1. `ipa_or_freq_headword_index`
    /// 2. `dictionary_index`
    /// 3. `index`
    pub fn _sort_term_dictionary_entry_simple_data_mut(data_list: &mut [impl IsTermType]) {
        data_list.sort_by(|v1, v2| {
            // 1. Sort by headword order (using ipa_or_freq_headword_index)
            v1._get_ipa_or_freq_headword_index()
                .cmp(&v2._get_ipa_or_freq_headword_index())
                // 2. Sort by dictionary order
                .then_with(|| v1.dictionary_index().cmp(&v2.dictionary_index()))
                // 3. Sort by original index (default order)
                .then_with(|| v1.index().cmp(&v2.index()))
        });
    }

    /// Sorts a slice of `TermDefinition` structs in place.
    ///
    /// The sorting criteria are applied in the following order:
    /// 1. `frequency_order` (ascending).
    /// 2. `dictionary_index` (ascending).
    /// 3. `score` (descending).
    /// 4. `headword_indices`:
    ///    a. Length of `headword_indices` (descending).
    ///    b. Element-wise values of `headword_indices` (ascending), if lengths are equal.
    /// 5. Original `index` (ascending) as a final tie-breaker.
    fn _sort_term_dictionary_entry_definitions_mut(definitions: &mut [TermDefinition]) {
        definitions.sort_by(|v1, v2| {
            // 1. Sort by frequency_order (ascending)
            v1.frequency_order
                .cmp(&v2.frequency_order)
                // 2. Sort by dictionary_index (ascending)
                .then_with(|| v1.dictionary_index.cmp(&v2.dictionary_index))
                .then_with(|| v2.score.cmp(&v1.score))
                // 4. Sort by headword_indices
                .then_with(|| {
                    // 4a. Length of headword_indices (descending)
                    // Compare lengths: v2's length vs v1's length for descending order.
                    v2.headword_indices
                        .len()
                        .cmp(&v1.headword_indices.len())
                        // 4b. Element-wise values (ascending), if lengths are equal.
                        // Vec<T>::cmp (where T: Ord)
                        // compares lexicographically if lengths are equal.
                        .then_with(|| v1.headword_indices.cmp(&v2.headword_indices))
                })
                // 5. Sort by original index (ascending)
                .then_with(|| v1.index.cmp(&v2.index))
        });
    }

    fn _flag_redundant_definition_tags(definitions: &mut [TermDefinition]) {
        if definitions.is_empty() {
            return;
        }

        let mut last_dictionary: Option<String> = None;
        let mut last_part_of_speech: Option<Vec<String>> = None;

        for TermDefinition {
            dictionary, tags, ..
        } in definitions
        {
            let tag_names_with_category =
                Translator::_get_tag_names_with_category(tags, "partOfSpeech");

            if last_dictionary.as_deref() != Some(dictionary.as_str()) {
                last_dictionary = Some(dictionary.clone());
                last_part_of_speech = None;
            }

            if last_part_of_speech.as_ref() == Some(&tag_names_with_category) {
                for tag in tags.iter_mut() {
                    if tag.category == "partOfSpeech" {
                        tag.redundant = true;
                    }
                }
            } else {
                last_part_of_speech = Some(tag_names_with_category);
            }
        }
    }

    fn _get_tag_names_with_category(tags: &[DictionaryTag], category: &str) -> Vec<String> {
        let mut res = tags
            .iter()
            .filter_map(|tag| {
                if tag.category != category {
                    return None;
                }
                Some(tag.name.clone())
            })
            .collect::<Vec<String>>();
        res.sort();
        res
    }

    fn _sort_term_dictionary_entries(
        &self,
        dictionary_entries: &mut [InternalTermDictionaryEntry],
    ) {

        dictionary_entries.sort_by(|v1, v2| {
            // 1. Sort by reading match (descending: true comes before false)
            // (v2.match_primary_reading ? 1 : 0) - (v1.match_primary_reading ? 1 : 0)
            // This means v2 true and v1 false -> 1 (v1 < v2, so v2 comes first)
            // v2 false and v1 true -> -1 (v1 > v2, so v1 comes first)
            // In Rust, .cmp orders bools as false < true. We want true first, so v2.cmp(&v1).
            let cmp = v2.match_primary_reading.cmp(&v1.match_primary_reading);
            if cmp != Ordering::Equal {
                return cmp;
            }

            // 2. Sort by length of source term (descending)
            // i = v2.max_original_text_length - v1.max_original_text_length;
            let cmp = v2
                .max_original_text_length
                .cmp(&v1.max_original_text_length);
            if cmp != Ordering::Equal {
                return cmp;
            }

            // 3. Sort by length of the shortest inflection chain (ascending)
            // Checking inflection length before text processing (e.g. decapitalization) ensures
            // sentence-initial verbs/adjectives ("Machen" -> "machen", 0 inflections) beat rare
            // inflected noun plurals ("Machen" -> "Mache", 1 inflection) while preserving exact
            // capitalized nouns ("Haus" -> "Haus", 0 inflections, 0 text processing).
            let len1 =
                self._get_shortest_inflection_chain_length(&v1.inflection_rule_chain_candidates);
            let len2 =
                self._get_shortest_inflection_chain_length(&v2.inflection_rule_chain_candidates);
            let cmp = len1.cmp(&len2);
            if cmp != Ordering::Equal {
                return cmp;
            }

            // 4. Sort by length of the shortest text processing chain (ascending)
            let tp_len1 = self._get_shortest_text_processing_chain_length(
                &v1.text_processor_rule_chain_candidates,
            );
            let tp_len2 = self._get_shortest_text_processing_chain_length(
                &v2.text_processor_rule_chain_candidates,
            );
            let cmp = tp_len1.cmp(&tp_len2);
            if cmp != Ordering::Equal {
                return cmp;
            }

            // 5. Sort by how many terms exactly match the source (descending)
            // i = v2.source_term_exact_match_count - v1.source_term_exact_match_count;
            let cmp = v2
                .source_term_exact_match_count
                .cmp(&v1.source_term_exact_match_count);
            if cmp != Ordering::Equal {
                return cmp;
            }

            // 5b. When both entries relied on deinflection, prefer explicit dictionary deinflections
            // (e.g. Wiktionary `form_of`: "weißt" -> "wissen") over algorithmic suffix guesses.
            let dict_deinflect1 = len1 > 0 && Self::_has_dictionary_deinflection(&v1.inflection_rule_chain_candidates, len1);
            let dict_deinflect2 = len2 > 0 && Self::_has_dictionary_deinflection(&v2.inflection_rule_chain_candidates, len2);
            let cmp = dict_deinflect2.cmp(&dict_deinflect1);
            if cmp != Ordering::Equal {
                return cmp;
            }

            // 6. Sort by frequency order (ascending)
            // i = v1.frequency_order - v2.frequency_order;
            let cmp = v1.frequency_order.cmp(&v2.frequency_order);
            if cmp != Ordering::Equal {
                return cmp;
            }

            // 7. Sort by dictionary order (ascending)
            // i = v1.dictionary_index - v2.dictionary_index;
            let cmp = v1.dictionary_index.cmp(&v2.dictionary_index);
            if cmp != Ordering::Equal {
                return cmp;
            }

            let cmp = v2.score.cmp(&v1.score);
            if cmp != Ordering::Equal {
                return cmp;
            }

            // 9. Sort by headword term text
            let headwords1 = &v1.headwords;
            let headwords2 = &v2.headwords;
            let min_len = headwords1.len().min(headwords2.len());

            for j in 0..min_len {
                let term1 = &headwords1[j].term;
                let term2 = &headwords2[j].term;

                // Sort by term length (descending)
                // i = term2.length - term1.length;
                let cmp_len = term2.chars().count().cmp(&term1.chars().count());
                if cmp_len != Ordering::Equal {
                    return cmp_len;
                }

                // Sort by string comparison (ascending)
                // i = stringComparer.compare(term1, term2);
                let cmp_str = term1.cmp(term2);
                if cmp_str != Ordering::Equal {
                    return cmp_str;
                }
            }
            v2.definitions.len().cmp(&v1.definitions.len())
        });
    }

    fn _get_shortest_text_processing_chain_length(
        &self,
        candidates: &[TextProcessorRuleChainCandidate],
    ) -> usize {
        candidates
            .iter()
            .map(|chain| chain.len())
            .min()
            .unwrap_or(0)
    }

    fn _get_shortest_inflection_chain_length(
        &self,
        candidates: &[InternalInflectionRuleChainCandidate],
    ) -> usize {
        candidates
            .iter()
            .map(|candidate| candidate.inflection_rules.len())
            .min()
            .unwrap_or(0)
    }

    fn _has_dictionary_deinflection(
        candidates: &[InternalInflectionRuleChainCandidate],
        target_len: usize,
    ) -> bool {
        candidates.iter().any(|c| {
            c.inflection_rules.len() == target_len
                && matches!(
                    c.source,
                    deinflector::transformer::InflectionSource::Dictionary
                        | deinflector::transformer::InflectionSource::Both
                )
        })
    }

    // Corrected _update_sort_frequencies
    fn _update_sort_frequencies(
        dictionary_entries: &mut [InternalTermDictionaryEntry],
        dictionary: &str,
        ascending: bool,
    ) {
        let mut frequency_map: FastHashMap<usize, i64> = FastHashMap::default();
        // Use .iter_mut() to get a mutable reference to each entry
        for entry in dictionary_entries.iter_mut() {
            let mut frequency_min = i64::MAX;
            let mut frequency_max = i64::MIN;
            for freq in &entry.frequencies {
                if freq.dictionary != dictionary {
                    continue;
                }
                frequency_map.insert(freq.headword_index, freq.frequency);
                frequency_min = frequency_min.min(freq.frequency);
                frequency_max = frequency_max.max(freq.frequency);
            }

            // Assign directly to the entry's field
            entry.frequency_order = match frequency_min <= frequency_max {
                true => match ascending {
                    true => frequency_min,
                    false => frequency_max.saturating_neg(),
                },
                false => match ascending {
                    true => i64::MAX,
                    false => 0,
                },
            };

            for def in entry.definitions.iter_mut() {
                frequency_min = i64::MAX;
                frequency_max = i64::MIN;
                for headword_index in &def.headword_indices {
                    if let Some(frequency) = frequency_map.get(headword_index) {
                        frequency_min = frequency_min.min(*frequency);
                        frequency_max = frequency_max.max(*frequency);
                    }
                }
                // Assign directly to the definition's field
                def.frequency_order = match frequency_min <= frequency_max {
                    true => match ascending {
                        true => frequency_min,
                        false => frequency_max.saturating_neg(),
                    },
                    false => match ascending {
                        true => i64::MAX,
                        false => 0,
                    },
                };
            }
            frequency_map.clear();
        }
    }

    fn _expand_tag_groups_and_group(&self, tag_expansion_targets: &mut [TagExpansionTarget]) {
        self._expand_tag_groups_mut(tag_expansion_targets);
        self._group_tags_mut(tag_expansion_targets);
    }

    fn _group_tags_mut(&self, tag_targets: &mut [TagExpansionTarget]) {
        for tag_expansion_target in tag_targets.iter_mut() {
            // 1. Skip if tags length is 1 or less
            if tag_expansion_target.tags.len() <= 1 {
                continue;
            }
            Translator::_merge_similar_tags_mut(&mut tag_expansion_target.tags);
            tag_expansion_target
                .tags
                .sort_by(|v1, v2| match v1.order.cmp(&v2.order) {
                    Ordering::Equal => v1.name.cmp(&v2.name),
                    non_eq => non_eq,
                });
        }
    }

    /// Merges similar tags within the given vector.
    /// Tags are considered similar if they have the same `name` and `category`.
    /// When merged, the first tag encountered (tag1) is updated:
    /// - `order` becomes the minimum of the two.
    /// - `score` becomes the maximum of the two.
    /// - `dictionaries` are combined.
    /// - `content` is combined uniquely using `_add_unique_simple`.
    ///   The second tag (tag2) is removed from the vector.
    pub fn _merge_similar_tags_mut(tags: &mut Vec<DictionaryTag>) {
        if tags.is_empty() {
            return;
        }

        let mut i = 0;
        while i < tags.len() {
            // `tags[i]` is our `tag1`.
            // We need to ensure that any data we read from `tags[i]` for comparison
            // is read before potentially creating mutable borrows for modification
            // if `tags[i]` and `tags[j]` were the same (not an issue here as j > i).

            let mut j = i + 1;
            while j < tags.len() {
                // `tags[j]` is our `tag2`.
                // We need to compare tags[i] and tags[j].
                // To avoid issues with multiple mutable borrows if Rust were stricter,
                // or complex borrow splitting, we can check names and categories first.
                // In this specific loop structure (i and j distinct, tags[i] modified
                // based on tags[j] which is then removed), it's generally manageable.

                if tags[j].name == tags[i].name && tags[j].category == tags[i].category {
                    // Match found, merge tags[j] into tags[i].

                    // Store values from tags[j] before it's removed or its data moved.
                    let tag2_order = tags[j].order;
                    let tag2_score = tags[j].score;
                    // The .dictionaries and .content will be moved from the removed tag.

                    // Update tag1 (tags[i])
                    tags[i].order = std::cmp::min(tags[i].order, tag2_order);
                    tags[i].score = tags[i].score.max(tag2_score); // For f64, .max() is fine.

                    // Remove tag2 (tags[j]) and get its owned data
                    let removed_tag = tags.remove(j);

                    // Merge dictionaries and content from the removed_tag into tags[i]
                    tags[i].dictionaries.extend(removed_tag.dictionaries); // Moves elements
                    Translator::_add_unique_simple(&mut tags[i].content, &removed_tag.content);

                    // `j` should NOT be incremented here, because `tags.remove(j)`
                    // shifted the next element into the current `j`th position.
                    // The loop condition `j < tags.len()` will correctly re-evaluate.
                } else {
                    // No match, move to the next `tags[j]`
                    j += 1;
                }
            }
            i += 1; // Move to the next `tags[i]`
        }
    }

    fn _expand_tag_groups_mut(&self, tag_targets: &mut [TagExpansionTarget]) {
        // `all_items` was an artifact of the initial incorrect cloning strategy.
        // Given our new approach where `target_map` is the source of truth
        // and we directly modify `tag_targets` in the final loop, `all_items` is
        // no longer needed. Removing it simplifies the code and avoids confusion.
        // let mut all_items: Vec<TagTargetItem> = Vec::new();

        let mut target_map: FastIndexMap<String, FastIndexMap<String, TagTargetItem>> =
            FastIndexMap::default();

        // First pass: Populate target_map and also store references to the original `tags` vectors.
        // We need to store a reference to the `tags` Vec<String> from the original `TagExpansionTarget`
        // so we can push the final `DictionaryTag` into it.
        // To do this, TagTargetItem needs to store a way to reference that specific `tags` vector.
        // Since `tags` is part of `tag_targets` (a mutable slice), and we iterate over `tag_targets`
        // with a mutable reference, we can pass `tags` as a mutable reference into the `TagTargetItem`.
        // However, `TagTargetItem` cannot directly hold `&'a mut Vec<String>` because its lifetime
        // would be tied to the outer `for target in tag_targets` loop.

        // A better way, as in the JS, is to store the `TagTargetItem` in `target_map`
        // and then in the final loop, *re-associate* with the original `tags` vector.
        // The `TagTargetItem.targets` field is currently `Vec<Vec<DictionaryTag>>`.
        // This is where the JS `item.targets.push(tags);` is interesting. In JS, `tags` is a reference
        // to the `tagTargets[x].tags` array. So `item.targets` stores references to the original arrays.
        // In Rust, `item.targets.push(tags.to_vec());` is pushing a *clone* of the current `tags` vector.
        // This implies that `item.targets` in Rust holds *snapshots* of `tags` at the time of creation.
        // This is problematic if the intent is to mutate the *original* `tags` vector in `tag_targets`.

        // Let's go back to the JS behavior:
        // `item.targets.push(tags);` means `item.targets` is `Array<Array<string>>` where the inner arrays
        // are *references* to the `tags` arrays from `tagTargets`.
        // When the final loop does `for (const tags of targets)`, `tags` here is a reference to the
        // original `tagTargets[x].tags` array, which is then mutated by `tags.push(...)`.

        // To mimic this without `Rc<RefCell>`, `TagTargetItem` cannot directly hold the `targets`
        // `Vec<Vec<DictionaryTag>>`. Instead, the final loop must explicitly find the `tags` vector
        // in the original `tag_targets` and populate it.

        // Let's modify TagTargetItem.targets to store a unique identifier for the original `tags` Vec.
        // Or, more simply, remove `TagTargetItem.targets` field.
        // The final loop will need to iterate through `tag_targets` and then
        // look up the corresponding `TagTargetItem` in `target_map`.

        // Let's simplify `TagTargetItem` and remove `targets` field, as it complicates things for Rust.
        // We'll rely on the final loop reconstructing the relationship.
        // Assuming TagTargetItem is updated to remove the `targets` field:
        // pub struct TagTargetItem {
        //     pub query: String,
        //     pub dictionary: String,
        //     pub tag_name: String,
        //     pub cache: Option<TagCache>, // This field is actually not needed in TagTargetItem with our current approach
        //     pub database_tag: Option<DatabaseTag>,
        // }

        // First pass: Populate target_map
        for target in tag_targets.iter() {
            // Iterate immutably to just read for map population
            let TagExpansionTarget {
                tags: _,
                tag_groups,
            } = target;
            for group in tag_groups {
                let TagGroup {
                    dictionary,
                    tag_names,
                } = group;
                let dictionary_items = target_map.entry(dictionary.clone()).or_default();
                for tag_name in tag_names {
                    dictionary_items.entry(tag_name.clone()).or_insert_with(|| {
                        let query = Translator::_get_base_name(tag_name);
                        TagTargetItem {
                            query,
                            dictionary: dictionary.clone(),
                            tag_name: tag_name.clone(),
                            // Starts as None, will be populated
                            // targets field removed from TagTargetItem
                            database_tag: None,
                            // you forgot to initialize these:
                            targets: vec![],
                            cache: None,
                        }
                    });
                }
            }
        }

        // Second pass: Identify non-cached items and populate their database_tag
        let mut non_cached_items_refs: Vec<&mut TagTargetItem> = Vec::new();
        let mut tag_cache_lock = self.tag_cache.write();

        for (dictionary_name, dictionary_items) in target_map.iter_mut() {
            let cache_for_dict = tag_cache_lock.entry(dictionary_name.clone()).or_default();

            for item in dictionary_items.values_mut() {
                let database_tag_from_cache = cache_for_dict.get(item.query.as_str());
                match database_tag_from_cache {
                    Some(database_tag) => {
                        // database_tag is already an &Option<DatabaseTag>
                        item.database_tag = database_tag.to_owned();
                    }
                    None => {
                        non_cached_items_refs.push(item);
                    }
                }
            }
        }

        if !non_cached_items_refs.is_empty() {
            let non_cached_queries: Vec<GenericQueryRequest> = non_cached_items_refs
                .iter()
                // &&mut TagTargetItem
                // dereference back to OG, then reborrow
                .map(|item_ref| (&**item_ref).into())
                .collect();

            let database_tags = self
            .db
            .find_tag_meta_bulk(&non_cached_queries)
            .unwrap_or_else(|e| {
                eprintln!(
                    "`find_tag_meta_bulk` threw an error in Translator::_expand_tag_groups\nreason: {e}"
                );
                vec![]
            });

            for (item_ref, database_tag_option) in non_cached_items_refs
                .into_iter()
                .zip(database_tags.into_iter())
            {
                // `database_tag_option` is already an `Option<DatabaseTag>`
                // from `find_tag_meta_bulk`.
                // Assign it directly.
                item_ref.database_tag = database_tag_option.clone();
                if let Some(cache) = tag_cache_lock.get_mut(&item_ref.dictionary) {
                    // if the cache exists, you can directly use the Option<DatabaseTag>
                    // as cache: &mut IndexMap<String, Option<DatabaseTag>> already.
                    cache.insert(item_ref.query.clone(), database_tag_option);
                }
            }
        }

        // Final pass: Iterate over the original `tag_targets` and populate their `tags` vector.
        // The `database_tag` values are now correctly updated in `target_map`.
        for target in tag_targets {
            // Iterate mutably over the original input
            let TagExpansionTarget { tags, tag_groups } = target;
            for group in tag_groups {
                let TagGroup {
                    dictionary,
                    tag_names,
                } = group;
                if let Some(dictionary_items) = target_map.get(dictionary) {
                    for tag_name in tag_names {
                        if let Some(item) = dictionary_items.get(tag_name) {
                            // `item.database_tag` is already an Option<DatabaseTag>.
                            // Pass it directly to `_create_dictionary_tag`.
                            tags.push(Translator::_create_dictionary_tag(
                                item.database_tag.clone(), // Clone the Option<DatabaseTag>
                                tag_name.clone(),
                                dictionary.clone(),
                            ));
                        }
                    }
                }
            }
        }
    }

    /// this is called _create_tag() in js
    fn _create_dictionary_tag(
        database_tag: Option<DatabaseTag>,
        name: String,
        dictionary: String,
    ) -> DictionaryTag {
        let Some(database_tag) = database_tag else {
            return DictionaryTag::new_default(name, dictionary);
        };
        let DatabaseTag {
            category,
            order,
            notes,
            score,
            ..
        } = database_tag;
        let category = match !category.is_empty() {
            true => category,
            false => String::from("default"),
        };
        let content = match !notes.is_empty() {
            true => vec![notes],
            false => vec![],
        };
        DictionaryTag {
            name,
            category,
            order: order as usize,
            score: score as usize,
            content,
            dictionaries: vec![dictionary],
            redundant: false,
        }
    }

    fn _get_base_name(name: &str) -> String {
        let Some(pos) = name.find(':') else {
            return name.to_string();
        };
        name[..pos].to_string()
    }

    fn _add_term_meta(
        &self,
        dictionary_entries: &mut [InternalTermDictionaryEntry],
        enabled_dictionary_map: &TermEnabledDictionaryMap,
        tag_aggregator: &mut TranslatorTagAggregator,
    ) {
        let mut headword_map: FastIndexMap<String, FastIndexMap<String, Vec<TermMetaHeadword>>> =
            FastIndexMap::default();
        let mut headword_map_keys: IndexSet<String> = IndexSet::new();
        // In JS, headwordReadingMaps is an array of the inner maps.
        // We will populate this after the first loop to correctly capture all data.
        let mut headword_reading_maps: Vec<FastIndexMap<String, Vec<TermMetaHeadword>>> =
            Vec::new();
        for (entry_idx, dictionary_entry) in dictionary_entries.iter().enumerate() {
            let current_pronunciations = &dictionary_entry.pronunciations;
            let current_frequencies = &dictionary_entry.frequencies;
            for (i, headword) in dictionary_entry.headwords.iter().enumerate() {
                let term = &headword.term;
                let reading = &headword.reading;
                let reading_map_for_term = headword_map.entry(term.clone()).or_insert_with(|| {
                    headword_map_keys.insert(term.clone());
                    FastIndexMap::default()
                });
                let targets_for_reading = reading_map_for_term.entry(reading.clone()).or_default();
                targets_for_reading.push(TermMetaHeadword {
                    original_index: entry_idx,
                    headword_index: i,
                    pronunciations: current_pronunciations.clone(),
                    frequencies: current_frequencies.clone(),
                });
            }
        }
        // Construct headword_reading_maps
        //match JS structure after headword_map is fully populated.
        // This ensures that headword_reading_maps[i] corresponds to headword_map_keys[i].
        for key in &headword_map_keys {
            if let Some(inner_map) = headword_map.get(key) {
                headword_reading_maps.push(inner_map.clone());
            } else {
                // Should not happen if logic is correct
                headword_reading_maps.push(FastIndexMap::default());
            }
        }
        if headword_map_keys.is_empty() {
            return;
        }
        let metas_result = self
            .db
            .find_term_meta_bulk(&headword_map_keys, enabled_dictionary_map);
        let metas = match metas_result {
            Ok(m) => m,
            Err(e) => {
                eprintln!("Failed to find term meta bulk: {e}");
                return;
            }
        };
        //dbg!("metas result len: {}", metas.len());
        for meta_entry in metas {
            let DatabaseTermMeta {
                // This is the index for headword_map_keys and headword_reading_maps
                index,
                mode,
                data,
                dictionary,
                ..
            } = meta_entry;

            let dictionary_index_val = Translator::_get_dictionary_order(
                &dictionary,
                &EnabledDictionaryMapType::Term(enabled_dictionary_map),
            );

            let dictionary_alias_val = Translator::_get_dictionary_alias(
                dictionary.clone(),
                &EnabledDictionaryMapType::Term(enabled_dictionary_map),
            );

            // JS: const map2 = headwordReadingMaps[index];
            if index >= headword_reading_maps.len() {
                eprintln!(
                    "Meta index {} out of bounds for headword_reading_maps (len {})",
                    index,
                    headword_reading_maps.len()
                );
                continue;
            }

            let map2 = &headword_reading_maps[index];
            for (reading_key_str, targets_vec) in map2.iter() {
                match &data {
                    DatabaseMetaMatchType::Frequency(ref freq_match_type) => {
                        if mode != TermMetaModeType::Freq {
                            continue;
                        }
                        // JS: hasReading
                        let mut has_reading_filter = false;
                        let frequency_data_value = match &freq_match_type.data {
                            // JS: frequency
                            TermMetaFreqDataMatchType::WithReading(data_with_reading) => {
                                if &data_with_reading.reading != reading_key_str {
                                    continue;
                                }
                                has_reading_filter = true;
                                data_with_reading.frequency.clone()
                            }
                            TermMetaFreqDataMatchType::Generic(generic_data) => {
                                generic_data.clone()
                            }
                        };
                        let freq_info = GenericFreqData::get_frequency_info(&frequency_data_value);
                        let frequency_value_to_store = clamp_i128_to_i64(freq_info.frequency);
                        let display_value_str = freq_info.display_value;
                        let display_value_parsed_bool = freq_info.display_value_parsed;
                        for target_meta_headword in targets_vec.iter() {
                            // JS: targets loop
                            let dict_entry_to_update =
                                &mut dictionary_entries[target_meta_headword.original_index];
                            let new_term_freq = Translator::_create_term_frequency_(
                                dict_entry_to_update.frequencies.len(),
                                target_meta_headword.headword_index,
                                dictionary.clone(),
                                dictionary_index_val,
                                dictionary_alias_val.clone(),
                                has_reading_filter,
                                frequency_value_to_store,
                                display_value_str.clone(),
                                display_value_parsed_bool,
                            );
                            dict_entry_to_update.frequencies.push(new_term_freq);
                        }
                    }
                    DatabaseMetaMatchType::Pitch(ref pitch_meta_data) => {
                        if mode != TermMetaModeType::Pitch {
                            continue;
                        }
                        if &pitch_meta_data.data.reading != reading_key_str {
                            continue;
                        }
                        // JS: pitches (array of PitchAccent)
                        // however _create_term_pronunciation takes the rust enum,
                        // js had multiple functions for this, so we combined it into one
                        let mut pitches_to_add: Vec<Pronunciation> = Vec::new();
                        // JS: data.pitches loop
                        for pitch_item_data in &pitch_meta_data.data.pitches {
                            // JS: tags2
                            let resolved_tags: Vec<DictionaryTag> = Vec::new();
                            if let Some(tags_from_data) = &pitch_item_data.tags {
                                // JS: if (Array.isArray(tags))
                                tag_aggregator.add_tags(
                                    &resolved_tags,
                                    &dictionary,
                                    tags_from_data,
                                );
                            }
                            let nasal_positions_vec = Translator::_vec_num_or_num_to_vec_u8(
                                pitch_item_data.nasal.as_ref(),
                            ); // JS: nasalPositions
                            let devoice_positions_vec = Translator::_vec_num_or_num_to_vec_u8(
                                pitch_item_data.devoice.as_ref(),
                            ); // JS: devoicePositions
                            pitches_to_add.push(Pronunciation::PitchAccent(PitchAccent {
                                term: TermPronunciationMatchType::PitchAccent,
                                position: pitch_item_data.position,
                                nasal_positions: nasal_positions_vec,
                                devoice_positions: devoice_positions_vec,
                                tags: resolved_tags,
                            }));
                        }
                        if pitches_to_add.is_empty() {
                            // Not explicitly in JS, but good practice
                            continue;
                        }
                        for target_meta_headword in targets_vec.iter() {
                            // JS: targets loop
                            let dict_entry_to_update =
                                &mut dictionary_entries[target_meta_headword.original_index];
                            let new_term_pron = Translator::_create_term_pronunciation(
                                dict_entry_to_update.pronunciations.len(),
                                target_meta_headword.headword_index,
                                dictionary.clone(),
                                dictionary_index_val,
                                dictionary_alias_val.clone(),
                                pitches_to_add.clone(),
                            );
                            dict_entry_to_update.pronunciations.push(new_term_pron);
                        }
                    }
                    DatabaseMetaMatchType::Phonetic(ref phonetic_meta_data) => {
                        if mode != TermMetaModeType::Ipa {
                            continue;
                        }
                        if &phonetic_meta_data.data.reading != reading_key_str {
                            continue;
                        }
                        // JS: phoneticTranscriptions
                        let mut phonetic_transcriptions_to_add: Vec<Pronunciation> = Vec::new();
                        for transcription_item in &phonetic_meta_data.data.transcriptions {
                            // JS: data.transcriptions loop
                            let resolved_ipa_tags: Vec<DictionaryTag> = Vec::new(); // JS: tags2
                            let tag_names_for_aggregator: Vec<String> = transcription_item
                                .tags
                                .iter()
                                .map(|tag| tag.name.clone())
                                .collect();
                            if !tag_names_for_aggregator.is_empty() {
                                // JS: if (Array.isArray(tags))
                                tag_aggregator.add_tags(
                                    &resolved_ipa_tags,
                                    &dictionary,
                                    &tag_names_for_aggregator,
                                );
                            }
                            phonetic_transcriptions_to_add.push(
                                Pronunciation::PhoneticTranscription(PhoneticTranscription {
                                    match_type: TermPronunciationMatchType::PhoneticTranscription,
                                    ipa: transcription_item.ipa.clone(),
                                    tags: resolved_ipa_tags,
                                }),
                            );
                            // The JS code pushes the transcription_item itself again,
                            // which seems redundant or a mistake
                            // as it would use the original tags, not the resolved_ipa_tags.
                            // For a 1-to-1, if the JS truly does this, it should be replicated.
                            // However, it's more logical to use
                            // resolved_ipa_tags for all additions if tags are processed.
                            // This implies only one push per item with processed tags.
                        }
                        if phonetic_transcriptions_to_add.is_empty() {
                            // Not explicitly in JS, but good practice
                            continue;
                        }
                        for target_meta_headword in targets_vec.iter() {
                            // JS: targets loop
                            let dict_entry_to_update =
                                &mut dictionary_entries[target_meta_headword.original_index];
                            let new_term_pron = Translator::_create_term_pronunciation(
                                dict_entry_to_update.pronunciations.len(),
                                target_meta_headword.headword_index,
                                dictionary.clone(),
                                dictionary_index_val,
                                dictionary_alias_val.clone(),
                                phonetic_transcriptions_to_add.clone(),
                            );
                            dict_entry_to_update.pronunciations.push(new_term_pron);
                        }
                    }
                }
            }
        }
    }

    fn _vec_num_or_num_to_vec_u8(opt_vnon: Option<&VecNumOrNum>) -> Vec<u8> {
        match opt_vnon {
            Some(VecNumOrNum::Vec(vec)) => vec.clone(),
            Some(VecNumOrNum::Num(num)) => vec![*num],
            None => Vec::new(),
        }
    }
    fn _create_term_frequency_(
        index: usize,
        headword_index: usize,
        dictionary: String,
        dictionary_index: usize,
        dictionary_alias: String,
        has_reading: bool,
        frequency: i64,
        display_value: Option<String>,
        display_value_parsed: bool,
    ) -> TermFrequency {
        TermFrequency {
            index,
            headword_index,
            dictionary,
            dictionary_index,
            dictionary_alias,
            has_reading,
            frequency,
            display_value,
            display_value_parsed,
        }
    }
    fn _create_term_pronunciation(
        index: usize,
        headword_index: usize,
        dictionary: String,
        dictionary_index: usize,
        dictionary_alias: String,
        pronunciations: Vec<Pronunciation>,
    ) -> TermPronunciation {
        TermPronunciation {
            index,
            headword_index,
            dictionary,
            dictionary_index,
            dictionary_alias,
            pronunciations,
        }
    }
    fn find_terms_internal(
        &self,
        text: &mut String,
        opts: &FindTermsOptions,
        tag_aggregator: &mut TranslatorTagAggregator,
        primary_reading: &str,
    ) -> FindInternalTermsResult {
        let FindTermsOptions {
            remove_non_japanese_characters,
            enabled_dictionary_map,
            ..
        } = opts;
        if *remove_non_japanese_characters && ["ja", "zh", "yue"].contains(&opts.language.as_str())
        {
            *text = Translator::get_japanese_chinese_only_text(text);
        }
        if text.is_empty() {
            return FindInternalTermsResult::default();
        }
        let deinflections = self._get_deinflections(text, opts);
        Translator::_get_dictionary_entries(
            &deinflections,
            enabled_dictionary_map,
            tag_aggregator,
            primary_reading,
        )
    }

    // Corrected logic for _remove_excluded_definitions
    fn _remove_excluded_definitions(
        dictionary_entries: &mut Vec<InternalTermDictionaryEntry>,
        exclude_dictionary_definitions: &FastIndexSet<String>,
    ) {
        dictionary_entries.retain_mut(|entry| {
            // Filter definitions and check if any were removed
            let original_def_len = entry.definitions.len();
            entry
                .definitions
                .retain(|def| !exclude_dictionary_definitions.contains(&def.dictionary));
            let definitions_were_removed = entry.definitions.len() != original_def_len;

            // Filter other fields
            entry
                .pronunciations
                .retain(|p| !exclude_dictionary_definitions.contains(&p.dictionary));
            entry
                .frequencies
                .retain(|f| !exclude_dictionary_definitions.contains(&f.dictionary));

            // Filter tags within definitions and headwords
            Translator::_remove_tag_groups_with_dictionary_mut(
                &mut entry.definitions,
                exclude_dictionary_definitions,
            );
            Translator::_remove_tag_groups_with_dictionary_mut(
                &mut entry.headwords,
                exclude_dictionary_definitions,
            );

            // FINAL DECISION:
            // If all definitions were removed, discard the entire entry.
            if entry.definitions.is_empty() {
                return false; // Discard
            }

            // If definitions were removed (but not all), clean up unused headwords.
            if definitions_were_removed {
                Translator::_remove_unused_headwords(entry);
            }

            true // Keep the entry
        });
    }

    fn _remove_unused_headwords(dictionary_entry: &mut InternalTermDictionaryEntry) {
        let mut remove_headword_indices: FastHashSet<usize> = FastHashSet::default();
        // Initially, mark all headword indices for removal.
        for i in 0..dictionary_entry.headwords.len() {
            remove_headword_indices.insert(i);
        }
        // Iterate through definitions to find used headword indices.
        // For any headword index found in a definition,
        // remove it from the `remove_headword_indices` set.
        for definition in &dictionary_entry.definitions {
            for &headword_index in &definition.headword_indices {
                remove_headword_indices.remove(&headword_index);
            }
        }
        // If no headwords are marked for removal, there's nothing to do.
        if remove_headword_indices.is_empty() {
            return;
        }
        // Create a map to store the remapping of old indices to new indices.
        let mut index_remap: FastHashMap<usize, usize> = FastHashMap::default();
        let mut new_headwords: Vec<TermHeadword> = Vec::new();
        let mut current_new_index = 0;
        // Iterate through the original headwords along with their original indices.
        for old_index in 0..dictionary_entry.headwords.len() {
            // If the current old_index is NOT in the set of indices to remove,
            // it means this headword should be kept.
            if !remove_headword_indices.contains(&old_index) {
                // Add the headword to our new list of headwords.
                // We clone here because we're taking ownership of the string for the new Vec.
                new_headwords.push(dictionary_entry.headwords[old_index].clone());
                // Map the old_index to its new position (current_new_index).
                index_remap.insert(old_index, current_new_index);
                // Increment the new_index for the next kept headword.
                current_new_index += 1;
            }
        }
        // Replace the old headwords Vec with the new one.
        dictionary_entry.headwords = new_headwords;
        let definitions: Vec<TermType> =
            iter_type_to_iter_variant!(dictionary_entry.definitions.clone(), TermType::Definition)
                .collect();
        let frequencies: Vec<TermType> =
            iter_type_to_iter_variant!(dictionary_entry.frequencies.clone(), TermType::Frequency)
                .collect();
        let pronunciations: Vec<TermType> = iter_type_to_iter_variant!(
            dictionary_entry.pronunciations.clone(),
            TermType::Pronunciation
        )
        .collect();
        let mut updates = [definitions, frequencies, pronunciations];
        for update in &mut updates {
            Translator::_update_term_headword_indices_mut(update, &index_remap);
        }
        dictionary_entry.definitions =
            iter_variant_to_iter_type!(updates[0].clone(), TermType::Definition);
        dictionary_entry.frequencies =
            iter_variant_to_iter_type!(updates[1].clone(), TermType::Frequency);
        dictionary_entry.pronunciations =
            iter_variant_to_iter_type!(updates[2].clone(), TermType::Pronunciation);
    }
    /// Updates headword indices for a collection of
    /// `TermType` items based on an index remap.
    ///
    /// This function combines the logic of updating
    /// `headword_indices` within `TermDefinition`
    /// and updating `headword_index` for `TermPronunciation` and `TermFrequency`,
    /// removing items of the latter two types if their index cannot be remapped.
    ///
    /// # Arguments
    ///
    /// * `terms`: A mutable vector of `TermType` items to process. Items may be modified or removed in place.
    /// * `index_remap`: A map where the key is the old headword index and the value is the new headword index.
    fn _update_term_headword_indices_mut(
        terms: &mut Vec<TermType>,
        index_remap: &FastHashMap<usize, usize>,
    ) {
        terms.retain_mut(|term_type| {
            match term_type {
                TermType::Definition(def) => {
                    // Update def.headword_indices in place.
                    // This creates a new Vec and replaces the old one, which is a clean way
                    // to handle removals and updates simultaneously for the inner Vec.
                    let mut updated_indices = Vec::with_capacity(def.headword_indices.len());
                    for &old_idx in &def.headword_indices {
                        if let Some(&new_idx) = index_remap.get(&old_idx) {
                            updated_indices.push(new_idx);
                        }
                    }
                    def.headword_indices = updated_indices;
                    // TermDefinition items are never removed from the outer `terms` Vec by this logic,
                    // only their internal `headword_indices` are modified.
                    true
                }
                TermType::Pronunciation(prono) => {
                    if let Some(&new_idx) = index_remap.get(&prono.headword_index) {
                        prono.headword_index = new_idx;
                        true // Keep the item as its index was successfully updated.
                    } else {
                        false // Remove the item as its headword_index could not be remapped.
                    }
                }
                TermType::Frequency(freq) => {
                    if let Some(&new_idx) = index_remap.get(&freq.headword_index) {
                        freq.headword_index = new_idx;
                        true // Keep the item as its index was successfully updated.
                    } else {
                        false // Remove the item as its headword_index could not be remapped.
                    }
                }
            }
        });
    }
    fn _remove_tag_groups_with_dictionary_mut(
        array: &mut [impl HasTags],
        exclude_dictionary_definitions: &FastIndexSet<String>,
    ) {
        for item in array {
            Translator::_remove_tag_items_with_dictionary(
                item._get_definition_tags_mut(),
                exclude_dictionary_definitions,
            );
        }
    }
    /// In JS: `_removeArrayItemsWithDictionary2`
    fn _remove_tag_items_with_dictionary(
        tags: &mut Vec<DictionaryTag>,
        exclude_dictionary_definitions: &FastIndexSet<String>,
    ) -> bool {
        let original_len = tags.len();
        tags.retain(|tag| {
            !Translator::_has_any(exclude_dictionary_definitions, tag.dictionaries.iter())
        });
        original_len != tags.len()
    }
    fn _has_any<'b, T: PartialEq + Eq + Hash + 'b, U: std::iter::Iterator<Item = &'b T>>(
        set: &FastIndexSet<T>,
        mut values: U,
    ) -> bool {
        values.any(|v| set.contains(v))
    }
    fn _remove_array_items_with_dictionary(
        terms: &[TermType],
        exclude_dictionary_definitions: &FastIndexSet<String>,
    ) -> Vec<TermType> {
        terms
            .iter()
            .filter_map(|term| {
                if !exclude_dictionary_definitions.contains(term.dictionary_and_alias().0) {
                    return Some(term.clone());
                }
                None
            })
            .collect()
    }
    fn _get_related_dictionary_entries(
        &self,
        dictionary_entries_input: &[InternalTermDictionaryEntry],
        options: &FindTermsOptions,
        tag_aggregator: &mut TranslatorTagAggregator,
    ) -> Vec<InternalTermDictionaryEntry> {
        let FindTermsOptions {
            main_dictionary,
            enabled_dictionary_map,
            language,
            primary_reading,
            ..
        } = options;
        // in js this is `type SequenceQuery` but I simplified this to use enums
        // instead of objects, to be generic.
        let mut sequence_list: Vec<GenericQueryRequest> = Vec::new();
        let mut grouped_dictionary_entries: Vec<DictionaryEntryGroup> = Vec::new();
        // Maps sequence (i64) to the index in `grouped_dictionary_entries` vector
        let mut grouped_dictionary_entries_map: FastHashMap<i64, usize> = FastHashMap::default();
        let mut ungrouped_dictionary_entries_map: FastIndexMap<String, InternalTermDictionaryEntry> =
            FastIndexMap::default();
        for dictionary_entry in dictionary_entries_input {
            // dictionary_entry is &InternalTermDictionaryEntry
            if let Some(first_definition) = dictionary_entry.definitions.first() {
                let id = &first_definition.id;
                let definition_dictionary = &first_definition.dictionary;
                if let Some(&sequence) = first_definition.sequences.first() {
                    if *definition_dictionary == *main_dictionary && sequence >= 0 {
                        let group_index_opt =
                            grouped_dictionary_entries_map.get(&sequence).copied();
                        let current_group_index = match group_index_opt {
                            Some(index) => index,
                            None => {
                                let new_group = DictionaryEntryGroup {
                                    ids: FastHashSet::default(),
                                    dictionary_entries: Vec::new(),
                                };
                                grouped_dictionary_entries.push(new_group);
                                let new_index = grouped_dictionary_entries.len() - 1;
                                sequence_list.push(GenericQueryRequest {
                                    query_type: QueryType::Sequence(sequence as i128),
                                    dictionary: definition_dictionary.clone(),
                                });
                                grouped_dictionary_entries_map.insert(sequence, new_index);
                                new_index
                            }
                        };
                        let group = &mut grouped_dictionary_entries[current_group_index];
                        group.dictionary_entries.push(dictionary_entry.clone());
                        group.ids.insert(id.clone());
                    } else {
                        ungrouped_dictionary_entries_map
                            .insert(id.clone(), dictionary_entry.clone());
                    }
                } else {
                    // If first_definition has no sequences,
                    // JS would error on destructuring [sequence]
                    // To align with entries that don't meet the criteria, add to ungrouped.
                    ungrouped_dictionary_entries_map.insert(id.clone(), dictionary_entry.clone());
                }
            } else {
                // If dictionary_entry has no definitions,
                // JS would error on destructuring definitions: [{...}]
                // Current Rust `if let` skips such entries. If it needs to be added to ungrouped,
                // an ID would be needed, but the current logic relies on first_definition.id.
            }
        }
        if !sequence_list.is_empty() {
            let secondary_search_dictionary_map =
                Translator::_get_secondary_search_dictionary_map(enabled_dictionary_map);
            self._add_related_dictionary_entries(
                &mut grouped_dictionary_entries,
                &mut ungrouped_dictionary_entries_map,
                sequence_list,
                enabled_dictionary_map,
                tag_aggregator,
                primary_reading,
            );
            for group in &mut grouped_dictionary_entries {
                Translator::_sort_term_dictionary_entries_by_id(&mut group.dictionary_entries);
            }
            if !ungrouped_dictionary_entries_map.is_empty()
                || !secondary_search_dictionary_map.is_empty()
            {
                self._add_secondary_related_dictionary_entries(
                    language,
                    &mut grouped_dictionary_entries,
                    &mut ungrouped_dictionary_entries_map,
                    enabled_dictionary_map,
                    &secondary_search_dictionary_map,
                    tag_aggregator,
                    primary_reading,
                )
            }
        }
        let mut new_dictionary_entries: Vec<InternalTermDictionaryEntry> = Vec::new();
        for group in &grouped_dictionary_entries {
            new_dictionary_entries.push(self._create_grouped_dictionary_entry(
                language,
                &group.dictionary_entries,
                true, // check_duplicate_definitions parameter in _create_grouped_dictionary_entry
                tag_aggregator,
                primary_reading,
            ));
        }
        let ungrouped_values_collected: Vec<InternalTermDictionaryEntry> =
            ungrouped_dictionary_entries_map.values().cloned().collect();
        new_dictionary_entries.extend(self._group_dictionary_entries_by_headword(
            language,
            &ungrouped_values_collected,
            tag_aggregator,
            primary_reading,
        ));
        new_dictionary_entries
    }
    fn _add_secondary_related_dictionary_entries(
        &self,
        language: &str,
        grouped_dictionary_entries: &mut [DictionaryEntryGroup],
        ungrouped_dictionary_entries_map: &mut FastIndexMap<String, InternalTermDictionaryEntry>,
        enabled_dictionary_map: &TermEnabledDictionaryMap,
        secondary_search_dictionary_map: &TermEnabledDictionaryMap,
        tag_aggregator: &mut TranslatorTagAggregator,
        primary_reading: &str,
    ) {
        // Prepare grouping info
        // In JavaScript, termList and targetList are built up.
        // termList stores {term, reading} objects.
        // targetList stores references to objects in targetMap.
        // targetMap maps a key (derived from term and normalizedReading) to an object { groups: [] }.
        // The 'groups' array in targetMap's values will store references to the original groups
        // from grouped_dictionary_entries that share the same term/reading.
        // Rust equivalent:
        // term_list will store TermExactQueryRequest structs.
        // `term_list`: Stores unique TermExactQueryRequest.
        let mut term_list: Vec<TermExactQueryRequest> = Vec::new();
        let reading_normalizer = self.reading_normalizers.get(language);

        // Reset and rebuild term_list and its parallel association list
        let mut target_list_data: Vec<Vec<usize>> = Vec::new(); // Stores indices of groups from `grouped_dictionary_entries`
        let mut key_to_term_list_idx_map: FastHashMap<(String, String), usize> =
            FastHashMap::default();
        for (group_idx, group) in grouped_dictionary_entries.iter().enumerate() {
            for dictionary_entry in &group.dictionary_entries {
                let headword = dictionary_entry.headwords.first().unwrap_or_else(|| {
                    panic!(
                        "DictionaryEntry is missing headwords (loop 2) for group_idx: {group_idx}"
                    )
                });
                let term = &headword.term;
                let reading = &headword.reading;
                let normalized_reading =
                    Translator::_get_or_default_normalized_reading(reading_normalizer, reading);
                let key = (term.clone(), normalized_reading);
                if let Some(&existing_term_idx) = key_to_term_list_idx_map.get(&key) {
                    // Term/reading already in term_list. Add current group_idx if not already present.
                    if !target_list_data[existing_term_idx].contains(&group_idx) {
                        target_list_data[existing_term_idx].push(group_idx);
                    }
                } else {
                    // New term/reading. Add to term_list and map.
                    let new_term_idx = term_list.len();
                    term_list.push(TermExactQueryRequest {
                        term: term.clone(),
                        reading: reading.clone(),
                    });
                    key_to_term_list_idx_map.insert(key, new_term_idx);
                    target_list_data.push(vec![group_idx]);
                }
            }
        }
        // Group unsequenced dictionary entries with sequenced entries that have a matching [term, reading].
        let mut ids_to_remove_from_ungrouped: FastHashSet<String> = FastHashSet::default();
        for (id, dictionary_entry) in ungrouped_dictionary_entries_map.iter() {
            let headword = dictionary_entry.headwords.first().unwrap_or_else(|| {
                panic!(
                    "Ungrouped DictionaryEntry ID '{id}' is missing headwords in _add_secondary_related_dictionary_entries"
                )
            });
            let term = &headword.term;
            let reading = &headword.reading;
            let normalized_reading =
                Translator::_get_or_default_normalized_reading(reading_normalizer, reading);
            let key = (term.clone(), normalized_reading);
            // Check if this term/reading key exists in our `key_to_term_list_idx_map`,
            // which means it's associated with one or more original groups.
            if let Some(&term_idx_in_list) = key_to_term_list_idx_map.get(&key) {
                // This ungrouped entry matches a term/reading found in the original groups.
                // Add this dictionary_entry to all original groups associated with this term/reading.
                let original_group_indices_for_this_term = &target_list_data[term_idx_in_list];
                let mut entry_processed_and_moved = false;
                for &original_group_idx in original_group_indices_for_this_term {
                    let group_to_update = &mut grouped_dictionary_entries[original_group_idx];
                    if group_to_update.ids.contains(id) {
                        continue; // Already has this specific entry by ID
                    }
                    group_to_update
                        .dictionary_entries
                        .push(dictionary_entry.clone());
                    group_to_update.ids.insert(id.clone());
                    entry_processed_and_moved = true;
                }
                if entry_processed_and_moved {
                    ids_to_remove_from_ungrouped.insert(id.clone());
                }
            }
        }
        for id in ids_to_remove_from_ungrouped {
            ungrouped_dictionary_entries_map.shift_remove_full(&id);
        }
        // Search database for additional secondary terms
        if term_list.is_empty() || secondary_search_dictionary_map.is_empty() {
            return;
        }
        // Assuming self.db.find_terms_exact_bulk exists and matches this signature:
        // fn find_terms_exact_bulk(&self, terms: &[TermExactQueryRequest], dictionaries: &TermEnabledDictionaryMap) -> Result<Vec<TermEntry>, YourDbErrorType>
        // And that TermEntry has an `index` field corresponding to the index in the input `terms` slice.
        let mut database_entries = self
            .db
            .find_terms_exact_bulk(&term_list, secondary_search_dictionary_map)
            .unwrap_or_else(|e| {
                eprintln!("Error finding terms exact bulk: {e:?}");
                Vec::new()
            });

        // this._sortDatabaseEntriesByIndex(databaseEntries);
        // Assuming TermEntry has an `index` field which is the original index from term_list
        database_entries.sort_by_key(|e| e.index);
        for database_entry in database_entries {
            // `database_entry.index` refers to the original index in `term_list`
            let original_req_index = database_entry.index; // This is the index in the `term_list`
            if original_req_index >= term_list.len() {
                eprintln!(
                    "Database returned out-of-bounds index {} for TermEntry id {}",
                    original_req_index, database_entry.id
                );
                continue;
            }
            let source_text = &term_list[original_req_index].term;
            // The groups to update are those associated with term_list[original_req_index].
            // These are found in target_list_data[original_req_index].
            let original_group_indices_for_this_db_entry = &target_list_data[original_req_index];
            for &group_idx_to_update in original_group_indices_for_this_db_entry {
                // Ensure group_idx_to_update is within bounds for `grouped_dictionary_entries`
                if group_idx_to_update >= grouped_dictionary_entries.len() {
                    eprintln!(
                        "Group index {} out of bounds for grouped_dictionary_entries (len {})",
                        group_idx_to_update,
                        grouped_dictionary_entries.len()
                    );
                    continue;
                }
                let group_to_update = &mut grouped_dictionary_entries[group_idx_to_update];
                if group_to_update.ids.contains(&database_entry.id) {
                    // This group already has this in the DB by id
                    continue;
                }
                let new_dictionary_entry =
                    Translator::_create_internal_term_dictionary_entry_from_database_entry(
                        database_entry.clone(),
                        source_text,
                        source_text,
                        source_text,
                        Vec::new(),
                        Vec::new(),
                        false,
                        enabled_dictionary_map,
                        tag_aggregator,
                        primary_reading,
                    );
                group_to_update
                    .dictionary_entries
                    .push(new_dictionary_entry);
                group_to_update.ids.insert(database_entry.id.clone());
                // If this ID was in ungrouped, remove it.
                // JS: ungroupedDictionaryEntriesMap.delete(id);
                ungrouped_dictionary_entries_map.shift_remove_full(&database_entry.id);
                // Use remove if order doesn't matter, or shift_remove if it does
            }
        }
    }

    fn _sort_term_dictionary_entries_by_id(dictionary_entries: &mut [InternalTermDictionaryEntry]) {
        if dictionary_entries.len() <= 1 {
            return;
        }
        dictionary_entries.sort_by(|a, b| a.definitions[0].id.cmp(&b.definitions[0].id));
    }
    fn _add_related_dictionary_entries(
        &self,
        grouped_dictionary_entries: &mut [DictionaryEntryGroup],
        ungrouped_dictionary_entries_map: &mut FastIndexMap<String, InternalTermDictionaryEntry>,
        sequence_list: Vec<GenericQueryRequest>,
        enabled_dictionary_map: &TermEnabledDictionaryMap,
        tag_aggregator: &mut TranslatorTagAggregator,
        primary_reading: &str,
    ) {
        // should match result instead of empty vec but
        // this is how yomitan_js does
        let database_entries: Vec<yomichanrs_importer::dictionary_database::TermEntry> = self
            .db
            .find_terms_by_sequence_bulk(sequence_list)
            .unwrap_or_default();

        for db_entry in database_entries {
            let TermEntry {
                id, term, index, ..
            } = &db_entry;
            // direct access because yomitan does
            let DictionaryEntryGroup {
                ids,
                dictionary_entries,
            } = &mut grouped_dictionary_entries[*index];
            if ids.contains(id) {
                continue;
            }
            let dictionary_entry =
                Translator::_create_internal_term_dictionary_entry_from_database_entry(
                    db_entry.clone(),
                    term,
                    term,
                    term,
                    vec![],
                    vec![],
                    false,
                    enabled_dictionary_map,
                    tag_aggregator,
                    primary_reading,
                );
            dictionary_entries.push(dictionary_entry);
            ids.insert(id.clone());
            // this could be optimized depending on if order matters
            // for now preserve order jic
            ungrouped_dictionary_entries_map.shift_remove_full(id);
        }
    }
    fn _get_secondary_search_dictionary_map(
        enabled_dictionary_map: &TermEnabledDictionaryMap,
    ) -> TermEnabledDictionaryMap {
        enabled_dictionary_map
            .iter()
            .filter_map(|(dictionary, details)| {
                if !details.allow_secondary_searches {
                    return None;
                }
                Some((dictionary.to_owned(), details.to_owned()))
            })
            .collect()
    }
    fn _group_dictionary_entries_by_headword(
        &self,
        language: &str,
        dictionary_entries: &[InternalTermDictionaryEntry],
        tag_aggregator: &mut TranslatorTagAggregator,
        primary_reading: &str,
    ) -> Vec<InternalTermDictionaryEntry> {
        let mut groups: FastIndexMap<
            (String, String, Vec<InternalInflectionRuleChainCandidate>),
            Vec<InternalTermDictionaryEntry>,
        > = FastIndexMap::default();
        let reading_normalizer = self.reading_normalizers.get(language);
        for dictionary_entry in dictionary_entries {
            let InternalTermDictionaryEntry {
                inflection_rule_chain_candidates,
                headwords,
                ..
            } = dictionary_entry;
            let TermHeadword { term, reading, .. } = headwords.first().unwrap_or_else(|| {
                panic!(
                    "in fn `_group_dictionary_entries_by_word`:
                            headwords[0] is None (this is infallible in JS)"
                )
            });
            let normalized_reading =
                Translator::_get_or_default_normalized_reading(reading_normalizer, reading);
            let key = (
                term.clone(),
                normalized_reading,
                inflection_rule_chain_candidates.clone(),
            );
            groups
                .entry(key)
                .or_default()
                .push(dictionary_entry.clone());
        }
        let new_dictionary_entries = groups
            .values()
            .map(|group_dictionary_entries| {
                self._create_grouped_dictionary_entry(
                    language,
                    group_dictionary_entries,
                    false,
                    tag_aggregator,
                    primary_reading,
                )
            })
            .collect();
        new_dictionary_entries
    }
    fn _get_or_default_normalized_reading(
        reading_normalizer: Option<&fn(&str) -> String>,
        reading: &str,
    ) -> String {
        if let Some(reading_normalizer) = reading_normalizer {
            reading_normalizer(reading)
        } else {
            reading.to_string()
        }
    }

    fn _create_grouped_dictionary_entry(
        &self,
        language: &str,
        dictionary_entries: &[InternalTermDictionaryEntry],
        mut check_duplicate_definitions: bool,
        tag_aggregator: &mut TranslatorTagAggregator,
        primary_reading: &str,
    ) -> InternalTermDictionaryEntry {
        // Headwords are generated before sorting,
        // so that the order of dictionaryEntries can be maintained
        let mut definition_entries = vec![];
        let mut headwords: FastIndexMap<(String, String), TermHeadword> = FastIndexMap::default();
        dictionary_entries.iter().for_each(|dictionary_entry| {
            let headword_index_map = self._add_term_headwords(
                language,
                &mut headwords,
                &dictionary_entry.headwords,
                tag_aggregator,
            );
            let term_dictionary_entry_with_map = InternalTermDictionaryEntryWithIndexes {
                index: definition_entries.len(),
                dictionary_entry: dictionary_entry.clone(),
                headword_indexes: headword_index_map,
            };
            definition_entries.push(term_dictionary_entry_with_map);
        });
        if definition_entries.len() <= 1 {
            check_duplicate_definitions = false;
        }
        // merge dictionary entry data
        let mut score = i64::MIN;
        let mut dictionary_index = usize::MAX;
        let mut dictionary_alias = "".to_string();
        let mut max_original_text_length = 0;
        let mut is_primary = false;
        let mut definitions: Vec<TermDefinition> = vec![];
        let mut definitions_map: Option<FastIndexMap<(String, Vec<TermGlossaryContentGroup>), usize>> =
            match check_duplicate_definitions {
                true => Some(FastIndexMap::default()),
                false => None,
            };
        let mut inflections: Option<Vec<InternalInflectionRuleChainCandidate>> = None;
        let mut text_processes: Option<Vec<TextProcessorRuleChainCandidate>> = None;
        for definition_entry in &definition_entries {
            let InternalTermDictionaryEntryWithIndexes {
                dictionary_entry,
                headword_indexes,
                ..
            } = definition_entry;
            score = score.max(dictionary_entry.score);
            dictionary_index = dictionary_index.min(dictionary_entry.dictionary_index);

            // yomitan actually doesn't add the alias, this diverges from js,
            // the rest is the same after this line
            dictionary_alias = dictionary_entry.dictionary_alias.clone();

            if dictionary_entry.is_primary {
                is_primary = true;
                max_original_text_length =
                    max_original_text_length.max(dictionary_entry.max_original_text_length);
                let dictionary_entry_inflections =
                    &dictionary_entry.inflection_rule_chain_candidates;
                let dictionary_entry_text_processes =
                    &dictionary_entry.text_processor_rule_chain_candidates;
                if inflections
                    .as_deref()
                    .is_none_or(|i| dictionary_entry_inflections.len() < i.len())
                {
                    inflections = Some(dictionary_entry_inflections.clone());
                }
                if text_processes
                    .as_deref()
                    .is_none_or(|tp| dictionary_entry_text_processes.len() < tp.len())
                {
                    text_processes = Some(dictionary_entry_text_processes.clone());
                }
            }
            if let Some(definitions_map) = definitions_map.as_mut() {
                Translator::_add_term_definitions(
                    &mut definitions,
                    definitions_map,
                    &dictionary_entry.definitions,
                    headword_indexes,
                    tag_aggregator,
                );
            } else {
                Translator::_add_term_definitions_fast(
                    &mut definitions,
                    &dictionary_entry.definitions,
                    headword_indexes,
                );
            }
        }
        let headwords_array: Vec<TermHeadword> = headwords.into_values().collect();
        let mut source_term_exact_match_count = 0;
        let mut match_primary_reading = false;
        for headword in &headwords_array {
            let TermHeadword {
                sources, reading, ..
            } = headword;
            if !primary_reading.is_empty() && reading == primary_reading {
                match_primary_reading = true;
            }
            for source in sources {
                if source.is_primary && source.match_source == TermSourceMatchSource::Term {
                    source_term_exact_match_count += 1;
                    break;
                }
            }
        }
        Translator::_create_internal_term_dictionary_entry(
            is_primary,
            text_processes.unwrap_or_default(),
            inflections.unwrap_or_default(),
            score,
            dictionary_index,
            dictionary_alias,
            source_term_exact_match_count,
            match_primary_reading,
            max_original_text_length,
            headwords_array,
            definitions,
        )
    }

    fn _add_term_definitions_fast(
        definitions: &mut Vec<TermDefinition>,
        new_definitions: &[TermDefinition],
        headword_index_map: &[usize],
    ) {
        for new_def in new_definitions {
            // Map the headword indices using the provided headword_index_map.
            let headword_indices_new: Vec<usize> = new_def
                .headword_indices
                .iter()
                .map(|&idx| headword_index_map[idx])
                .collect();
            // The index of the new definition is the current length of definitions.
            let index = definitions.len();
            definitions.push(Translator::_create_term_definition(
                index,
                headword_indices_new,
                new_def.dictionary.clone(),
                new_def.dictionary_index,
                new_def.dictionary_alias.clone(),
                new_def.id.clone(),
                new_def.score,
                new_def.sequences.clone(),
                new_def.is_primary,
                new_def.tags.clone(),
                new_def.entries.clone(),
            ));
        }
    }

    fn _add_term_definitions(
        definitions: &mut Vec<TermDefinition>,
        definitions_map: &mut FastIndexMap<(String, Vec<TermGlossaryContentGroup>), usize>,
        new_definitions: &[TermDefinition],
        headword_index_map: &[usize],
        tag_aggregator: &mut TranslatorTagAggregator,
    ) {
        new_definitions.iter().for_each(|new_definition| {
            let TermDefinition {
                index: _,
                headword_indices,
                dictionary,
                dictionary_index: _,
                dictionary_alias: _,
                sequences,
                id: _,
                score: _,
                is_primary,
                tags,
                entries,
                frequency_order: _,
            } = new_definition;
            let key = (dictionary.clone(), entries.clone());
            let def_idx = if let Some(&existing_idx) = definitions_map.get(&key) {
                let definition = &mut definitions[existing_idx];
                if *is_primary {
                    definition.is_primary = true;
                }
                Translator::_add_unique_simple(&mut definition.sequences, sequences);
                existing_idx
            } else {
                let TermDefinition {
                    id,
                    index: _,
                    headword_indices: _,
                    dictionary,
                    dictionary_index,
                    dictionary_alias,
                    score,
                    frequency_order: _,
                    sequences,
                    is_primary,
                    tags: _,
                    entries,
                } = new_definition.clone();
                let def_idx = definitions.len();
                let new_def = Translator::_create_term_definition(
                    def_idx,
                    vec![],
                    dictionary,
                    dictionary_index,
                    dictionary_alias,
                    id,
                    score,
                    sequences,
                    is_primary,
                    vec![],
                    entries,
                );
                definitions.push(new_def);
                definitions_map.insert(key, def_idx);
                def_idx
            };
            let definition_ref = &mut definitions[def_idx];
            for headword_index in headword_indices {
                Translator::_add_unique_term_headword_index(
                    &mut definition_ref.headword_indices,
                    headword_index_map[*headword_index],
                );
            }
            tag_aggregator.merge_tags(&definition_ref.tags, tags);
        });
    }
    /// this is a binary search
    fn _add_unique_term_headword_index(headword_indices: &mut Vec<usize>, headword_index: usize) {
        match headword_indices.binary_search(&headword_index) {
            Ok(_) => {} // The element already exists, do nothing.
            Err(pos) => headword_indices.insert(pos, headword_index),
        }
    }
    fn _add_term_headwords(
        &self,
        language: &str,
        headwords_map: &mut FastIndexMap<(String, String), TermHeadword>,
        headwords: &[TermHeadword],
        tag_aggregator: &mut TranslatorTagAggregator,
    ) -> Vec<usize> {
        headwords
            .iter()
            .map(|current_input_hw| {
                let TermHeadword {
                    term,
                    reading,
                    sources,
                    tags,
                    word_classes,
                    ..
                } = current_input_hw;
                let reading_normalizer_opt = self.reading_normalizers.get(language);
                let normalized_reading =
                    Translator::_get_or_default_normalized_reading(reading_normalizer_opt, reading);
                let key = (term.clone(), normalized_reading);
                let new_hw_potential_index = headwords_map.len();
                let map_hw_ref_mut = headwords_map.entry(key).or_insert_with(|| {
                    Translator::_create_term_headword(
                        new_hw_potential_index,
                        term.to_string(),
                        reading.to_string(),
                        Vec::new(),
                        Vec::new(),
                        Vec::new(), // Initial empty vectors
                    )
                });
                Translator::_add_unique_sources(&mut map_hw_ref_mut.sources, sources);
                Translator::_add_unique_simple(&mut map_hw_ref_mut.word_classes, word_classes);
                tag_aggregator.merge_tags(&map_hw_ref_mut.tags, tags);
                map_hw_ref_mut.index
            })
            .collect()
    }
    /// this deviates from JS.
    /// js loops through the `list` array everytime within `new_items` for_each(),
    /// here we create a set so it becomes O(1).
    ///
    /// depending on if duplicates existing (on purpose) this might be incorrect.
    fn _add_unique_simple<T>(list: &mut Vec<T>, new_items: &[T])
    where
        T: Eq + Hash + Clone,
    {
        if list.len() + new_items.len() <= 16 {
            for item in new_items {
                if !list.contains(item) {
                    list.push(item.clone());
                }
            }
            return;
        }
        let mut existing_items_set: FastHashSet<&T> = list.iter().collect();
        let mut to_push = Vec::new();
        for item in new_items {
            if existing_items_set.insert(item) {
                to_push.push(item.clone());
            }
        }
        list.extend(to_push);
    }
    fn _add_unique_sources(sources: &mut Vec<TermSource>, new_sources: &[TermSource]) {
        if new_sources.is_empty() {
            return;
        };
        if sources.is_empty() {
            sources.extend(new_sources.to_vec());
            return;
        }
        new_sources.iter().for_each(|new_source| {
            let TermSource {
                original_text,
                transformed_text,
                deinflected_text,
                match_type,
                match_source,
                is_primary,
            } = new_source;
            let has = sources.iter_mut().any(|src| {
                if src.original_text == *original_text
                    && src.transformed_text == *transformed_text
                    && src.deinflected_text == *deinflected_text
                    && src.match_type == *match_type
                    && src.match_source == *match_source
                {
                    if *is_primary {
                        src.is_primary = true;
                    }
                    return true;
                }
                false
            });
            if !has {
                sources.push(new_source.clone());
            }
        });
    }
    fn _get_dictionary_entries(
        deinflections: &[DatabaseDeinflection],
        enabled_dictionary_map: &FindTermDictionaryMap,
        tag_aggregator: &mut TranslatorTagAggregator,
        primary_reading: &str,
    ) -> FindInternalTermsResult {
        let mut original_text_length = 0;
        let mut dictionary_entries: Vec<InternalTermDictionaryEntry> = vec![];
        let mut ids: FastHashSet<String> = FastHashSet::default();
        for deinflection in deinflections {
            let DatabaseDeinflection {
                database_entries,
                original_text,
                transformed_text,
                deinflected_text,
                text_processor_rule_chain_candidates,
                inflection_rule_chain_candidates,
                ..
            } = deinflection;
            if database_entries.is_empty() {
                continue;
            }
            original_text_length = original_text.len().max(original_text_length);
            for database_entry in database_entries {
                let id = database_entry.id.clone();
                if !ids.contains(id.as_str()) {
                    let dictionary_entry =
                        Translator::_create_internal_term_dictionary_entry_from_database_entry(
                            database_entry.clone(),
                            original_text,
                            transformed_text,
                            deinflected_text,
                            text_processor_rule_chain_candidates.clone(),
                            inflection_rule_chain_candidates.clone(),
                            true,
                            enabled_dictionary_map,
                            tag_aggregator,
                            primary_reading,
                        );
                    dictionary_entries.push(dictionary_entry);
                    ids.insert(id);
                    continue;
                }
                let Some(existing_index) = dictionary_entries
                    .iter()
                    .position(|entry| entry.definitions.iter().any(|def| def.id == id))
                else {
                    continue;
                };
                let existing_transformed_len = dictionary_entries[existing_index]
                    .headwords
                    .first()
                    .expect("existing entries first headword is None (this is infallible in JS)")
                    .sources
                    .first()
                    .expect("existing entries first source is None (this is insaffilble in JS)")
                    .transformed_text
                    .len();
                if transformed_text.len() < existing_transformed_len {
                    continue;
                }
                if transformed_text.len() > existing_transformed_len {
                    let term_dictionary_entry =
                        Translator::_create_internal_term_dictionary_entry_from_database_entry(
                            database_entry.clone(),
                            original_text,
                            transformed_text,
                            deinflected_text,
                            text_processor_rule_chain_candidates.clone(),
                            inflection_rule_chain_candidates.clone(),
                            true,
                            enabled_dictionary_map,
                            tag_aggregator,
                            primary_reading,
                        );
                    dictionary_entries[existing_index] = term_dictionary_entry;
                } else {
                    let existing_entry = &mut dictionary_entries[existing_index];
                    Translator::_merge_inflection_rule_chains(
                        existing_entry,
                        inflection_rule_chain_candidates,
                    );
                    Translator::_merge_text_processor_rule_chains(
                        existing_entry,
                        text_processor_rule_chain_candidates,
                    );
                }
            }
        }
        FindInternalTermsResult {
            dictionary_entries,
            original_text_length: clamp_i128_to_i64(original_text_length as i128),
        }
    }
    fn _merge_text_processor_rule_chains(
        existing_entry: &mut InternalTermDictionaryEntry,
        text_processor_rule_chain_candidates: &[TextProcessorRuleChainCandidate],
    ) {
        for text_processor_rules in text_processor_rule_chain_candidates {
            if existing_entry
                .text_processor_rule_chain_candidates
                .iter()
                .any(|chain| {
                    Translator::_are_arrays_equal_ignore_order(chain, text_processor_rules)
                })
            {
            } else {
                existing_entry
                    .text_processor_rule_chain_candidates
                    .push(text_processor_rules.clone());
            }
        }
    }
    /// mutates the existing_entry
    fn _merge_inflection_rule_chains(
        existing_entry: &mut InternalTermDictionaryEntry,
        inflection_rule_chain_candidates: &[InternalInflectionRuleChainCandidate],
    ) {
        for candidate in inflection_rule_chain_candidates {
            let InternalInflectionRuleChainCandidate {
                source,
                inflection_rules,
            } = candidate;
            // Use iter_mut() to get mutable references so we can modify the found chain
            if let Some(duplicate) = existing_entry
                .inflection_rule_chain_candidates
                .iter_mut()
                .find(|chain| {
                    Translator::_are_arrays_equal_ignore_order(
                        &chain.inflection_rules,
                        inflection_rules,
                    )
                })
            {
                if duplicate.source != *source {
                    duplicate.source = InflectionSource::Both;
                }
            } else {
                let new_rule_chain_candidate = InternalInflectionRuleChainCandidate {
                    source: *source,
                    inflection_rules: inflection_rules.clone(),
                };
                existing_entry
                    .inflection_rule_chain_candidates
                    .push(new_rule_chain_candidate);
            }
        }
    }

    fn _are_arrays_equal_ignore_order(x: &[impl AsRef<str>], y: &[impl AsRef<str>]) -> bool {
        if x.len() != y.len() {
            return false;
        }

        let mut frequency_counter = FastHashMap::default();

        for element_ref in x {
            *frequency_counter.entry(element_ref.as_ref()).or_insert(0) += 1;
        }

        for element_ref in y {
            let count = frequency_counter.entry(element_ref.as_ref()).or_insert(0);
            if *count == 0 {
                return false; // Found an element in y that's not in x or has excess frequency
            }
            *count -= 1;
        }

        // All elements in y were accounted for in the frequency map.
        // Since the lengths are equal, the arrays are permutations of each other.
        true
    }

    /// [TermGlossary]
    fn _create_internal_term_dictionary_entry_from_database_entry(
        database_entry: yomichanrs_importer::dictionary_database::TermEntry,
        original_text: &str,
        transformed_text: &str,
        deinflected_text: &str,
        text_processor_rule_chain_candidates: Vec<TextProcessorRuleChainCandidate>,
        inflection_rule_chain_candidates: Vec<InternalInflectionRuleChainCandidate>,
        is_primary: bool,
        enabled_dictionary_map: &FindTermDictionaryMap,
        tag_aggregator: &mut TranslatorTagAggregator,
        primary_reading: &str,
    ) -> InternalTermDictionaryEntry {
        let TermEntry {
            id,
            index: _,
            term,
            reading: raw_reading,
            sequence: raw_sequence,
            match_type,
            match_source,
            definition_tags,
            term_tags,
            rules,
            definitions,
            score,
            dictionary,
        } = database_entry;
        let content_definitions: Vec<TermGlossaryContentGroup> = definitions
            .clone()
            .into_iter()
            .filter_map(|def| match def {
                TermGlossaryGroupType::Content(c) => Some(c),
                TermGlossaryGroupType::Deinflection(_) => None,
            })
            .collect();
        let reading = match raw_reading.is_empty() {
            true => term.clone(),
            false => raw_reading,
        };
        let match_primary_reading = !primary_reading.is_empty() && reading == primary_reading;
        let dictionary_index = Translator::_get_dictionary_order(
            &dictionary,
            &EnabledDictionaryMapType::Term(enabled_dictionary_map),
        );
        let dictionary_alias = Translator::_get_dictionary_alias(
            dictionary.clone(),
            &EnabledDictionaryMapType::Term(enabled_dictionary_map),
        );
        let source_term_exact_match_count = match is_primary && deinflected_text == term {
            true => 1,
            false => 0,
        };
        let source = Translator::_create_source(
            original_text.to_owned(),
            transformed_text.to_owned(),
            deinflected_text.to_owned(),
            match_type,
            match_source,
            is_primary,
        );
        let max_original_text_length = original_text.len();
        let has_sequence = raw_sequence >= 0;
        let sequence = match has_sequence {
            true => clamp_i128_to_i64(raw_sequence),
            false => -1,
        };
        let score = clamp_i128_to_i64(score);
        let headword_tag_groups: Vec<DictionaryTag> = vec![];
        let definition_tag_groups: Vec<DictionaryTag> = vec![];
        tag_aggregator.add_tags(&headword_tag_groups, &dictionary, &term_tags);
        tag_aggregator.add_tags(&definition_tag_groups, &dictionary, &definition_tags);
        let headwords = vec![Translator::_create_term_headword(
            0,
            term,
            reading,
            vec![source],
            headword_tag_groups,
            rules,
        )];
        let definitions = vec![Translator::_create_term_definition(
            0,
            vec![0],
            dictionary,
            dictionary_index,
            dictionary_alias.clone(),
            id,
            score,
            vec![sequence],
            is_primary,
            definition_tag_groups,
            content_definitions,
        )];
        Translator::_create_internal_term_dictionary_entry(
            is_primary,
            text_processor_rule_chain_candidates,
            inflection_rule_chain_candidates,
            score,
            dictionary_index,
            dictionary_alias,
            source_term_exact_match_count,
            match_primary_reading,
            max_original_text_length,
            headwords,
            definitions,
        )
    }
    fn _create_term_definition(
        index: usize,
        headword_indices: Vec<usize>,
        dictionary: String,
        dictionary_index: usize,
        dictionary_alias: String,
        id: String,
        score: i64,
        sequences: Vec<i64>,
        is_primary: bool,
        tags: Vec<DictionaryTag>,
        entries: Vec<TermGlossaryContentGroup>,
    ) -> TermDefinition {
        TermDefinition {
            id,
            index,
            headword_indices,
            dictionary,
            dictionary_alias,
            dictionary_index,
            score,
            frequency_order: 0,
            sequences,
            is_primary,
            tags,
            entries,
        }
    }
    fn _create_term_headword(
        index: usize,
        term: String,
        reading: String,
        sources: Vec<TermSource>,
        tags: Vec<DictionaryTag>,
        word_classes: Vec<String>,
    ) -> TermHeadword {
        TermHeadword {
            index,
            term,
            reading,
            sources,
            tags,
            word_classes,
        }
    }
    fn _create_internal_term_dictionary_entry(
        is_primary: bool,
        text_processor_rule_chain_candidates: Vec<TextProcessorRuleChainCandidate>,
        inflection_rule_chain_candidates: Vec<InternalInflectionRuleChainCandidate>,
        score: i64,
        dictionary_index: usize,
        dictionary_alias: String,
        source_term_exact_match_count: usize,
        match_primary_reading: bool,
        max_original_text_length: usize,
        headwords: Vec<TermHeadword>,
        definitions: Vec<TermDefinition>,
    ) -> InternalTermDictionaryEntry {
        InternalTermDictionaryEntry {
            entry_type: TermSourceMatchSource::Term,
            is_primary,
            text_processor_rule_chain_candidates,
            inflection_rule_chain_candidates,
            score,
            frequency_order: 0,
            dictionary_index,
            source_term_exact_match_count,
            max_original_text_length,
            headwords,
            definitions,
            dictionary_alias,
            match_primary_reading,
            pronunciations: vec![],
            frequencies: vec![],
        }
    }
    fn _create_source(
        original_text: String,
        transformed_text: String,
        deinflected_text: String,
        match_type: TermSourceMatchType,
        match_source: TermSourceMatchSource,
        is_primary: bool,
    ) -> TermSource {
        TermSource {
            original_text,
            transformed_text,
            deinflected_text,
            match_type,
            match_source,
            is_primary,
        }
    }
    fn _get_dictionary_alias(
        dictionary: String,
        enabled_dictionary_map: &EnabledDictionaryMapType,
    ) -> String {
        match enabled_dictionary_map {
            EnabledDictionaryMapType::Term(m) => match m.get(&dictionary) {
                Some(info) => info.alias.clone(),
                None => dictionary,
            },
            EnabledDictionaryMapType::Kanji(m) => match m.get(&dictionary) {
                Some(info) => info.alias.clone(),
                None => dictionary,
            },
        }
    }
    fn _get_dictionary_order(
        dictionary: &str,
        enabled_dictionary_map: &EnabledDictionaryMapType,
    ) -> usize {
        match enabled_dictionary_map {
            EnabledDictionaryMapType::Term(map) => {
                // If found, extract the index; if not, use the length of the map.
                map.get(dictionary)
                    .map(|info| info.index)
                    .unwrap_or(map.len())
            }
            EnabledDictionaryMapType::Kanji(map) => map
                .get(dictionary)
                .map(|info| info.index)
                .unwrap_or(map.len()),
        }
    }

    fn _get_deinflections(&self, text: &str, opts: &FindTermsOptions) -> Vec<DatabaseDeinflection> {
        let mut deinflections = if opts.deinflect {
            match self._get_algorithm_deinflections(text, opts) {
                Ok(d) => d,
                Err(err) => {
                    tracing::warn!("Deinflection unavailable for '{}': {err:?}", opts.language);
                    vec![Translator::_create_deinflection(
                        text,
                        text,
                        text,
                        0,
                        vec![],
                        vec![],
                    )]
                }
            }
        } else {
            vec![Translator::_create_deinflection(
                text,
                text,
                text,
                0,
                vec![],
                vec![],
            )]
        };
        if deinflections.is_empty() {
            return vec![];
        }
        let FindTermsOptions {
            match_type,
            language,
            enabled_dictionary_map,
            ..
        } = opts;
        self._add_entries_to_deinflections(
            language,
            &mut deinflections,
            enabled_dictionary_map,
            *match_type,
        );
        let dictionary_deinflections = self._get_dictionary_deinflections(
            language,
            &deinflections,
            enabled_dictionary_map,
            *match_type,
        );
        deinflections.extend(dictionary_deinflections);
        for deinflection in &mut deinflections {
            for entry in deinflection.database_entries.iter_mut() {
                entry
                    .definitions
                    .retain(|def| !matches!(def, TermGlossaryGroupType::Deinflection(_)))
            }
            deinflection
                .database_entries
                .retain(|entry| !entry.definitions.is_empty());
        }
        deinflections.retain(|deinflection| !deinflection.database_entries.is_empty());
        deinflections
    }

    fn _get_dictionary_deinflections(
        &self,
        language: &str,
        deinflections_input: &[DatabaseDeinflection],
        enabled_dictionary_map: &FindTermDictionaryMap,
        match_type: TermSourceMatchType,
    ) -> Vec<DatabaseDeinflection> {
        let mut dictionary_deinflections = Self::_collect_dictionary_deinflections(
            deinflections_input,
            enabled_dictionary_map,
        );
        self._add_entries_to_deinflections(
            language,
            &mut dictionary_deinflections,
            enabled_dictionary_map,
            match_type,
        );
        self._filter_dictionary_deinflections_by_inferred_pos(
            language,
            &mut dictionary_deinflections,
            enabled_dictionary_map,
        );
        dictionary_deinflections
    }

    fn _is_verbal_dictionary_inflection_rule(rule: &str) -> bool {
        rule.split(|c: char| !c.is_alphanumeric())
            .filter(|tok| !tok.is_empty())
            .any(|tok| {
                matches!(
                    tok.to_ascii_lowercase().as_str(),
                    "indicative"
                        | "subjunctive"
                        | "imperative"
                        | "preterite"
                        | "imperfect"
                        | "pluperfect"
                        | "aorist"
                        | "conditional"
                        | "infinitive"
                        | "participle"
                        | "gerund"
                        | "supine"
                        | "past"
                        | "present"
                        | "future"
                )
            })
    }

    fn _infer_dictionary_deinflection_conditions(
        &self,
        language: &str,
        chains: &[InternalInflectionRuleChainCandidate],
    ) -> usize {
        if chains.is_empty() {
            return 0;
        }
        let v_flag = self
            .mlt
            .get_condition_flags_from_condition_type(language, "v");
        if v_flag == 0 {
            return 0;
        }
        let all_verbal = chains.iter().all(|chain| {
            chain
                .inflection_rules
                .iter()
                .any(|rule| Self::_is_verbal_dictionary_inflection_rule(rule))
        });
        if all_verbal {
            v_flag
        } else {
            0
        }
    }

    fn _filter_dictionary_deinflections_by_inferred_pos(
        &self,
        language: &str,
        dictionary_deinflections: &mut [DatabaseDeinflection],
        enabled_dictionary_map: &FindTermDictionaryMap,
    ) {
        for deinflection in dictionary_deinflections.iter_mut() {
            let inferred_cond = self._infer_dictionary_deinflection_conditions(
                language,
                &deinflection.inflection_rule_chain_candidates,
            );
            if inferred_cond == 0 {
                continue;
            }

            let mut filterable_dicts: FastHashSet<String> = FastHashSet::default();
            for entry in &deinflection.database_entries {
                let pos_filter_enabled = enabled_dictionary_map
                    .get(&entry.dictionary)
                    .map(|ed| ed.parts_of_speech_filter)
                    .unwrap_or(true);
                if !pos_filter_enabled {
                    continue;
                }
                let has_content = entry
                    .definitions
                    .iter()
                    .any(|def| !matches!(def, TermGlossaryGroupType::Deinflection(_)));
                if !has_content {
                    continue;
                }
                let def_cond = self
                    .mlt
                    .get_condition_flags_from_parts_of_speech(language, &entry.rules);
                if LanguageTransformer::conditions_match(inferred_cond, def_cond) {
                    filterable_dicts.insert(entry.dictionary.clone());
                }
            }

            if filterable_dicts.is_empty() {
                continue;
            }

            deinflection.database_entries.retain(|entry| {
                if !filterable_dicts.contains(entry.dictionary.as_str()) {
                    return true;
                }
                let def_cond = self
                    .mlt
                    .get_condition_flags_from_parts_of_speech(language, &entry.rules);
                LanguageTransformer::conditions_match(inferred_cond, def_cond)
            });
        }
    }

    fn _collect_dictionary_deinflections(
        deinflections_input: &[DatabaseDeinflection],
        enabled_dictionary_map: &FindTermDictionaryMap,
    ) -> Vec<DatabaseDeinflection> {
        let mut best_steps: FastHashMap<(&str, &str), usize> = FastHashMap::default();
        for deinflection_item in deinflections_input {
            let min_alg_len = deinflection_item
                .inflection_rule_chain_candidates
                .iter()
                .map(|c| c.inflection_rules.len())
                .min()
                .unwrap_or(0);
            let has_empty_alg = min_alg_len == 0;
            for entry in &deinflection_item.database_entries {
                if entry
                    .definitions
                    .iter()
                    .any(|def| !matches!(def, TermGlossaryGroupType::Deinflection(_)))
                {
                    let key = (
                        deinflection_item.original_text.as_str(),
                        deinflection_item.deinflected_text.as_str(),
                    );
                    let best = best_steps.entry(key).or_insert(usize::MAX);
                    *best = (*best).min(min_alg_len);
                }
                let use_deinflections = enabled_dictionary_map
                    .get(&entry.dictionary)
                    .map(|ed| ed.use_deinflections)
                    .unwrap_or(true);
                if has_empty_alg && use_deinflections {
                    for definition_variant in &entry.definitions {
                        if let TermGlossaryGroupType::Deinflection(d) = definition_variant {
                            if !d.form_of.is_empty() {
                                let key = (
                                    deinflection_item.original_text.as_str(),
                                    d.form_of.as_str(),
                                );
                                let best = best_steps.entry(key).or_insert(usize::MAX);
                                *best = (*best).min(1);
                            }
                        }
                    }
                }
            }
        }

        let mut dictionary_deinflections: Vec<DatabaseDeinflection> = Vec::new();
        for deinflection_item in deinflections_input {
            let DatabaseDeinflection {
                original_text,
                transformed_text,
                text_processor_rule_chain_candidates,
                database_entries,
                ..
            } = deinflection_item;
            let algorithm_chains = &deinflection_item.inflection_rule_chain_candidates;
            for entry in database_entries {
                let TermEntry {
                    dictionary,
                    definitions,
                    ..
                } = entry;
                let entry_dictionary = enabled_dictionary_map.get(dictionary);
                let use_deinflections = match entry_dictionary {
                    Some(ed) => ed.use_deinflections,
                    None => true,
                };
                if !use_deinflections {
                    continue;
                }
                for definition_variant in definitions {
                    if let TermGlossaryGroupType::Deinflection(term_glossary_deinflection) =
                        definition_variant
                    {
                        let TermGlossaryDeinflection {
                            form_of,
                            rules: inflection_rules,
                        } = term_glossary_deinflection;
                        if form_of.is_empty() {
                            continue;
                        }
                        let best_known_steps = best_steps
                            .get(&(original_text.as_str(), form_of.as_str()))
                            .copied();
                        let is_round_trip = form_of.eq_ignore_ascii_case(transformed_text)
                            || form_of.eq_ignore_ascii_case(original_text);
                        let inflection_rule_chain_candidates: Vec<
                            InternalInflectionRuleChainCandidate,
                        > = algorithm_chains
                            .iter()
                            .filter_map(|alg_chain_candidate| {
                                let alg_inflections = &alg_chain_candidate.inflection_rules;
                                let source = if alg_inflections.is_empty() {
                                    InflectionSource::Dictionary
                                } else {
                                    let chained_steps = alg_inflections.len() + 1;
                                    if is_round_trip
                                        || best_known_steps
                                            .is_some_and(|best| chained_steps > best)
                                    {
                                        return None;
                                    }
                                    InflectionSource::Both
                                };
                                let inflection_rule_chain_candidates: SmallVec<[CompactString; 4]> =
                                    alg_inflections
                                        .iter()
                                        .cloned()
                                        .chain(inflection_rules.iter().map(|rule| CompactString::from(rule.as_str())))
                                        .collect();
                                Some(InternalInflectionRuleChainCandidate {
                                    source,
                                    inflection_rules: inflection_rule_chain_candidates,
                                })
                            })
                            .collect();
                        if inflection_rule_chain_candidates.is_empty() {
                            continue;
                        }
                        let dictionary_deinflection = Translator::_create_deinflection(
                            original_text,
                            transformed_text,
                            form_of,
                            0,
                            text_processor_rule_chain_candidates.clone(),
                            inflection_rule_chain_candidates,
                        );

                        dictionary_deinflections.push(dictionary_deinflection);
                    }
                }
            }
        }
        dictionary_deinflections
    }

    fn _get_algorithm_deinflections(
        &self,
        text: &str,
        opts: &FindTermsOptions,
    ) -> Result<Vec<DatabaseDeinflection>, TranslatorError> {
        let language = opts.language.clone();
        let Some(processors_for_lang) = self.text_processors.get(language.as_str()) else {
            return Err(TranslatorError::UnsupportedLanguage(language));
        };
        let PreAndPostProcessorsWithId { pre, post } = processors_for_lang;
        let mut db_deinflections: Vec<DatabaseDeinflection> = Vec::new();
        // for reusing text processor's outputs
        let mut source_cache = FastIndexMap::default();
        let mut raw_source = text.to_string();
        while !raw_source.is_empty() {
            let text_replacements = Translator::_get_text_replacement_variants(opts);
            let pre_processed_text_variants = Translator::_get_text_variants(
                &raw_source,
                pre,
                text_replacements,
                &mut source_cache,
            );
            for pre_processed_variant in pre_processed_text_variants {
                let (source, preprocessor_rule_chain_candidates) = pre_processed_variant;
                let deinflections = self.mlt.transform(&language, &source);
                for deinflection in deinflections {
                    let TransformedText {
                        trace, conditions, ..
                    } = deinflection;

                    let postprocessed_text_variants = Translator::_get_text_variants(
                        &deinflection.text,
                        post,
                        vec![None],
                        &mut source_cache,
                    );
                    for post_processed_variant in postprocessed_text_variants {
                        let (transformed_text, postprocessor_rule_chain_candidates) =
                            post_processed_variant;
                        let inflection_rule_chain_candidate =
                            InternalInflectionRuleChainCandidate {
                                source: InflectionSource::Algorithm,
                                inflection_rules: trace
                                    .iter()
                                    .map(|frame| CompactString::from(frame.transform.as_ref()))
                                    .collect(),
                            };
                        // every combination of preprocessor rule candidates
                        // and postprocessor rule candidates
                        let text_processor_rule_chain_candidates: Vec<
                            TextProcessorRuleChainCandidate,
                        > = preprocessor_rule_chain_candidates
                            .iter()
                            .flat_map(|pre_candidate_slice| {
                                postprocessor_rule_chain_candidates.iter().map(
                                    move |post_candidate_slice| {
                                        pre_candidate_slice
                                            .iter()
                                            .cloned()
                                            .chain(post_candidate_slice.iter().cloned())
                                            .collect::<TextProcessorRuleChainCandidate>()
                                    },
                                )
                            })
                            .collect();
                        let new_deinflection = Translator::_create_deinflection(
                            &raw_source,
                            &source,
                            &transformed_text,
                            conditions,
                            text_processor_rule_chain_candidates,
                            vec![inflection_rule_chain_candidate],
                        );
                        db_deinflections.push(new_deinflection);
                    }
                }
            }
            raw_source = Translator::_get_next_substring(opts.search_resolution, &raw_source);
        }
        // unused
        let _has_bueno_candidate = db_deinflections
            .iter()
            .any(|d| d.deinflected_text == "bueno");
        Ok(db_deinflections)
    }

    fn _get_text_variants(
        text: &str,
        text_processors: &[TextProcessorWithId],
        text_replacements: FindTermsTextReplacements,
        text_cache: &mut TextCache,
    ) -> VariantAndTextProcessorRuleChainCandidatesMap {
        let mut variants_map: VariantAndTextProcessorRuleChainCandidatesMap =
            FastIndexMap::default();
        variants_map.insert(text.to_string(), vec![SmallVec::new()]);
        for (id, replacement) in text_replacements.iter().enumerate() {
            let Some(replacement) = replacement else {
                continue;
            };
            let k = Translator::_apply_text_replacements(text, replacement);
            let v = vec![smallvec::smallvec![CompactString::from(format!(
                "Text Replacement {id}"
            ))]];
            variants_map.insert(k, v);
        }
        for processor in text_processors {
            let TextProcessorWithId { id, processor } = processor;
            let TextProcessor {
                options, process, ..
            } = processor;
            let mut new_variants_map: VariantAndTextProcessorRuleChainCandidatesMap =
                FastIndexMap::default();
            for variant in variants_map.iter() {
                let (variant, current_preprocessor_rule_chain_candidates) = variant;
                for opt in options.iter() {
                    let processed = Translator::_get_processed_text(
                        text_cache,
                        variant.clone(),
                        id.to_string(),
                        opt.clone(),
                        *process,
                    );
                    // ignore if applying text_processor !change source
                    if processed == *variant {
                        new_variants_map
                            .entry(processed)
                            .or_insert_with(|| current_preprocessor_rule_chain_candidates.clone());
                    } else {
                        let mapped = current_preprocessor_rule_chain_candidates
                            .iter()
                            .map(|candidate| {
                                let mut c = candidate.clone();
                                c.push(CompactString::from(*id));
                                c
                            });
                        new_variants_map
                            .entry(processed)
                            .or_default()
                            .extend(mapped);
                    }
                }
            }
            variants_map = new_variants_map;
        }
        variants_map
    }

    // In impl<'a> Translator<'a>

    fn _add_entries_to_deinflections(
        &self,
        language: &str,
        deinflections: &mut [DatabaseDeinflection],
        enabled_dictionary_map: &FindTermDictionaryMap,
        match_type: TermSourceMatchType,
    ) {
        if deinflections.is_empty() {
            return;
        }

        // Step 1: Group mutable references to the original deinflections by their term.
        // This is the equivalent of JS `_groupDeinflectionsByTerm` but for mutable Rust.
        let mut unique_deinflections_map: FastIndexMap<String, Vec<&mut DatabaseDeinflection>> =
            FastIndexMap::default();
        for deinflection in deinflections.iter_mut() {
            // Do not process empty strings.
            if deinflection.deinflected_text.is_empty() {
                continue;
            }
            unique_deinflections_map
                .entry(deinflection.deinflected_text.clone())
                .or_default()
                .push(deinflection);
        }

        if unique_deinflections_map.is_empty() {
            return;
        }

        // Step 2: Get the unique terms for the DB query
        // and the corresponding groups of mutable references.
        let unique_deinflection_terms: Vec<String> =
            unique_deinflections_map.keys().cloned().collect();

        // Note: `into_values()` consumes the map.
        // This is fine as we don't need the map afterward.
        let mut unique_deinflection_groups: Vec<Vec<&mut DatabaseDeinflection>> =
            unique_deinflections_map.into_values().collect();

        // Step 3: Query the database.
        let database_entries = match self
            .db
            .find_terms_bulk(
                &unique_deinflection_terms,
                enabled_dictionary_map,
                match_type,
            ) {
            Ok(entries) => entries,
            Err(e) => {
                log::error!("Database error in find_terms_bulk: {}", e);
                Vec::new()
            }
        };
        // println!(
        //     "found {} for:\n unique_deinflections_terms: {:#?}, enabled_dictionary_map: {:#?}",
        //     database_entries.len(),
        //     &unique_deinflection_terms,
        //     &enabled_dictionary_map
        // );

        // Step 4: Match the results back to the original deinflections via the grouped mutable references.
        self._match_entries_to_deinflections(
            language,
            &database_entries,
            &mut unique_deinflection_groups,
            enabled_dictionary_map,
        );
    }

    fn _match_entries_to_deinflections(
        &self,
        language: &str,
        database_entries: &[TermEntry],
        // The data structure now matches the JS: an array of arrays (of mutable refs).
        unique_deinflection_arrays: &mut [Vec<&mut DatabaseDeinflection>],
        enabled_dictionary_map: &FindTermDictionaryMap,
    ) {
        for entry in database_entries {

            let entry_dictionary = enabled_dictionary_map
                .get(&entry.dictionary)
                .unwrap_or_else(|| {
                    panic!(
                        "{} was not found in enabled_dictionary_map",
                        &entry.dictionary
                    )
                });

            let definition_conditions = self
                .mlt
                .get_condition_flags_from_parts_of_speech(language, &entry.rules);

            // Get the group of deinflections corresponding to this database entry's index.
            if let Some(deinflection_group) = unique_deinflection_arrays.get_mut(entry.index) {
                // Iterate through each deinflection in the group and push the entry.
                // This replicates the one-to-many mapping.
                for deinflection in deinflection_group.iter_mut() {
                    if !entry_dictionary.parts_of_speech_filter
                        || LanguageTransformer::conditions_match(
                            deinflection.conditions,
                            definition_conditions,
                        )
                    {
                        // `deinflection` is `&mut &mut DatabaseDeinflection`, so we dereference it
                        // to access the `database_entries` field and push the cloned entry.
                        deinflection.database_entries.push(entry.clone());
                    }
                }
            } else {
                panic!("index {} out of bounds, length {}", entry.index, unique_deinflection_arrays.len());
            }
        }
    }

    /// this might be incorrect based on the javascript function
    fn _group_deinflections_by_term(
        deinflections: &[DatabaseDeinflection],
    ) -> FastIndexMap<String, Vec<DatabaseDeinflection>> {
        let mut result: FastIndexMap<String, Vec<DatabaseDeinflection>> = FastIndexMap::default();
        for deinflection in deinflections {
            let key = deinflection.deinflected_text.clone();
            result.entry(key).or_default().push(deinflection.clone());
        }
        result
    }

    /// helper function to return `(opts: FindTermOptions).text_replacements`
    fn _get_text_replacement_variants(opts: &FindTermsOptions) -> FindTermsTextReplacements {
        opts.text_replacements.clone()
    }
    fn _create_deinflection(
        original_text: &str,
        transformed_text: &str,
        deinflected_text: &str,
        conditions: usize,
        text_processor_rule_chain_candidates: Vec<TextProcessorRuleChainCandidate>,
        inflection_rule_chain_candidates: Vec<InternalInflectionRuleChainCandidate>,
    ) -> DatabaseDeinflection {
        DatabaseDeinflection {
            original_text: original_text.to_string(),
            transformed_text: transformed_text.to_string(),
            deinflected_text: deinflected_text.to_string(),
            conditions,
            text_processor_rule_chain_candidates,
            inflection_rule_chain_candidates,
            database_entries: vec![],
        }
    }
    fn _apply_text_replacements(text: &str, replacements: &[FindTermsTextReplacement]) -> String {
        let mut text = text.to_string();
        for replacement in replacements {
            let FindTermsTextReplacement {
                pattern,
                replacement,
                is_global,
            } = replacement;
            text = apply_text_replacement(&text, pattern, replacement, is_global);
        }
        text
    }
    // `or_default()` might not have the same behavior as the javascript version
    fn _get_processed_text(
        text_cache: &mut TextCache,
        text_key: String,
        id_key: String,
        setting: TextProcessorSetting,
        process: fn(&str, TextProcessorSetting) -> String,
    ) -> String {
        // Level 1: Access or create the cache for the given `text_key`.
        // `entry` API gets a mutable reference to the value if key exists,
        // or inserts a new IndexMap and returns a mutable reference to it.
        let level1_map = text_cache.entry(text_key.clone()).or_default();
        // Level 2: Access or create the cache for the given `id_key` within level1_map.
        let level2_map = level1_map.entry(id_key).or_default();
        // Level 3: Check if the (setting -> processed_text) mapping exists in level2_map.
        if let Some(cached_processed_text_ref) = level2_map.get(&setting) {
            // Cache hit: `cached_processed_text_ref` is `&&'static str`.
            cached_processed_text_ref.to_string()
        } else {
            // Cache miss: process the text, store it in the cache, and then return it.
            let processed_text_string: String = process(&text_key, setting.clone());
            level2_map.insert(setting, processed_text_string.clone());
            processed_text_string
        }
    }
    fn _get_next_substring(search_resolution: SearchResolution, current_str: &str) -> String {
        let end_byte_index: usize;
        if search_resolution == SearchResolution::Word {
            if let Some(mat) = GET_NEXT_SUBSTRING_REGEX.find(current_str).unwrap() {
                end_byte_index = mat.start();
            } else {
                end_byte_index = 0;
            }
        } else {
            let char_count = current_str.chars().count();
            if char_count <= 1 {
                end_byte_index = 0;
            } else {
                end_byte_index = current_str.char_indices().nth(char_count - 1).unwrap().0;
            }
        }
        String::from(&current_str[0..end_byte_index])
    }
    /// Returns the initial portion of a string containing only Japanese or Chinese characters.
    ///
    /// It scans the input string and returns a slice ending just before the first
    /// character that is not considered Japanese or Chinese. If all characters
    /// are Japanese or Chinese, the entire input string slice is returned.
    ///
    /// # Arguments
    /// * `text` - The input string slice to process.
    ///
    /// # Returns
    /// A string slice containing only the leading Japanese/Chinese characters.
    fn get_japanese_chinese_only_text(text: &str) -> String {
        // .char_indices() iterates, giving the starting byte index and the char.
        for (byte_index, c) in text.char_indices() {
            // `c` *is* the character (Unicode Scalar Value).
            let code_point = c as u32;
            // Check if the character is *not* Japanese and *not* Chinese.
            if !is_code_point_japanese(code_point) && !is_code_point_chinese(code_point) {
                // If it's not, we've found the boundary.
                // We return a slice from the beginning (0) up to the
                // *start* of the current non-matching character (byte_index).
                return text[..byte_index].to_string();
            }
        }
        // If the loop finished without returning, it means all characters
        // were either Japanese or Chinese. Return the whole string.
        text.to_string()
    }
}

static GET_NEXT_SUBSTRING_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[^\p{L}][\p{L}\p{N}]*$").expect("Invalid get_next_substring_regex pattern")
});

#[derive(Clone, Debug)]
pub struct TagGroup {
    dictionary: String,
    tag_names: Vec<String>,
}

pub type TagCache = FastIndexMap<String, Option<DatabaseTag>>;

#[derive(Clone, Debug, PartialEq)]
pub struct TagTargetItem {
    pub query: String,
    pub dictionary: String,
    pub tag_name: String,
    pub cache: Option<TagCache>,
    pub database_tag: Option<DatabaseTag>,
    pub targets: Vec<Vec<DictionaryTag>>,
}

#[derive(Clone, Debug)]
struct TagExpansionTarget {
    tags: Vec<DictionaryTag>,
    tag_groups: Vec<TagGroup>,
}

#[derive(Clone, Debug, Default)]
struct TranslatorTagAggregator {
    tag_expansion_target_map: FastIndexMap<Vec<DictionaryTag>, Vec<TagGroup>>,
}
impl TranslatorTagAggregator {
    /// Adds tags to a specific dictionary group associated with a primary list of tags.
    ///
    /// # Arguments
    /// * `tags_key` - The primary list of DictionaryTags (the key).
    /// * `dictionary_name` - The name of the dictionary to associate the new tag names with.
    /// * `tag_names_to_add` - A slice of tag names to add to the specified dictionary group.
    pub fn add_tags(
        &mut self,
        tags_key: &[DictionaryTag],
        dictionary_name: &str,
        tag_names_to_add: &[String],
    ) {
        if tag_names_to_add.is_empty() {
            return;
        }
        let target_collection_of_tag_groups = self._get_or_create_tag_groups(tags_key);
        let specific_tag_group = Self::_get_or_create_tag_group_in_collection(
            target_collection_of_tag_groups,
            dictionary_name,
        );
        Self::_add_unique_tags_to_group(specific_tag_group, tag_names_to_add);
    }
    /// Adds new tag names to a TagGroup, ensuring uniqueness.
    fn _add_unique_tags_to_group(tag_group: &mut TagGroup, new_tag_names_slice: &[String]) {
        for tag_name_to_add in new_tag_names_slice {
            if !tag_group.tag_names.contains(tag_name_to_add) {
                tag_group.tag_names.push(tag_name_to_add.clone());
            }
        }
    }
    /// Retrieves all tag expansion targets.
    /// Each target consists of a list of primary tags and their associated grouped tags.
    pub fn get_tag_expansion_targets(&self) -> Vec<TagExpansionTarget> {
        self.tag_expansion_target_map
            .iter()
            .map(|(tags_vec, tag_groups_vec)| TagExpansionTarget {
                tags: tags_vec.clone(),
                tag_groups: tag_groups_vec.clone(),
            })
            .collect()
    }
    /// Merges tag groups from a source entry (identified by `tags_key_source`)
    /// into a target entry (identified by `tags_key_target`).
    pub fn merge_tags(
        &mut self,
        tags_key_target: &[DictionaryTag], // The key for the destination entry
        tags_key_source: &[DictionaryTag], // The key for the source entry
    ) {
        // Get the source tag groups.
        // We clone them here to avoid borrowing issues,
        // as we'll need mutable access to
        // `self.tag_expansion_target_map` shortly after for the target.
        let source_groups_list_option = self.tag_expansion_target_map.get(tags_key_source).cloned(); // Clones Option<Vec<TagGroup>>
        if let Some(source_groups_list) = source_groups_list_option {
            // Now `source_groups_list` is an owned Vec<TagGroup>.
            // Get or create the target collection of tag groups.
            // This mutably borrows `self`.
            let target_collection_of_tag_groups = self._get_or_create_tag_groups(tags_key_target);
            for source_tag_group_item in source_groups_list {
                // For each TagGroup from the source,
                // find/create a corresponding one in the target's collection
                // and add its tags.
                let specific_target_tag_group = Self::_get_or_create_tag_group_in_collection(
                    target_collection_of_tag_groups,
                    &source_tag_group_item.dictionary,
                );
                Self::_add_unique_tags_to_group(
                    specific_target_tag_group,
                    &source_tag_group_item.tag_names,
                );
            }
        }
        // If `tags_key_source` is not in the map,
        // `source_groups_list_option` is None, and nothing happens,
        // which matches the original JavaScript logic.
    }
    // --- Helper Methods (private by default) ---
    /// Gets or creates a mutable reference to the list of TagGroups for a given key.
    /// The key `tags_key_slice` is cloned to
    /// create an owned `Vec<DictionaryTag>` for map insertion if needed.
    fn _get_or_create_tag_groups(
        &mut self,
        tags_key_slice: &[DictionaryTag],
    ) -> &mut Vec<TagGroup> {
        self.tag_expansion_target_map
            // Clones the slice into an owned Vec for the key
            .entry(tags_key_slice.to_vec())
            .or_default()
    }
    /// Finds or creates a specific TagGroup within a given collection of
    /// TagGroups, based on dictionary name.
    /// Returns a mutable reference to the TagGroup.
    fn _get_or_create_tag_group_in_collection<'cl>(
        collection_of_tag_groups: &'cl mut Vec<TagGroup>,
        dictionary_name: &str,
    ) -> &'cl mut TagGroup {
        // 1. Search for the index using an *immutable* borrow first.
        //    This borrow ends as soon as `position` gets its value.
        let position = collection_of_tag_groups
            .iter()
            .position(|group| group.dictionary == dictionary_name);
        // 2. Check if we found an index.
        if let Some(pos) = position {
            // If yes, *now* we create a mutable borrow using the index
            // and return it immediately. The compiler knows this is safe
            // because we don't proceed to the `push` part.
            return &mut collection_of_tag_groups[pos];
        }
        // 3. If we didn't find it, we reach here. No borrows are active.
        //    Create the new group.
        let new_tag_group = TagGroup {
            dictionary: dictionary_name.to_string(),
            tag_names: Vec::new(),
        };
        // 4. Perform a mutable borrow for `push`. This is safe.
        collection_of_tag_groups.push(new_tag_group);
        // 5. Perform a mutable borrow for `last_mut`. This is safe.
        //    We `unwrap` because we *know* we just pushed an element.
        //    This borrow is then returned.
        collection_of_tag_groups.last_mut().unwrap()
    }
}

// never used
// #[derive(Clone, Debug, PartialEq, Eq, Hash)]
// struct SequenceQuery {
//     query: i128,
//     dictionary: String,
// }
//
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize, Default)]
pub enum FindTermsMode {
    #[default]
    Simple,
    Group,
    Merge,
    Split,
}

trait HasTags {
    fn _get_definition_tags_mut(&mut self) -> &mut Vec<DictionaryTag>;
}
impl HasTags for TermDefinition {
    fn _get_definition_tags_mut(&mut self) -> &mut Vec<DictionaryTag> {
        &mut self.tags
    }
}
impl HasTags for TermHeadword {
    fn _get_definition_tags_mut(&mut self) -> &mut Vec<DictionaryTag> {
        &mut self.tags
    }
}

#[derive(thiserror::Error, Debug)]
pub enum TermTypeError {
    #[error("could not convert from TermType::{}: to {target}", 
        value.name_as_str()
    )]
    TryFrom {
        value: TermType,
        target: &'static str,
    },
}
/// used to differentiate between the following:
/// [TermDefinition]
/// [TermPronunciation]
/// [TermFrequency]
#[derive(Clone, PartialEq, Debug, From)]
pub enum TermType {
    Definition(TermDefinition),
    Pronunciation(TermPronunciation),
    Frequency(TermFrequency),
}
impl TermType {
    /// returns the name of the variant
    fn name_as_str(&self) -> &'static str {
        match &self {
            Self::Definition(_) => "Definition",
            Self::Frequency(_) => "Frequency",
            Self::Pronunciation(_) => "Pronunciation",
        }
    }
}

/// helper to not need to match on enum variants to get fields
pub trait IsTermType {
    // TermDefinition sorting
    /// only exists on [TermDefinition]
    // TermFrequency/TermPronunciation sorting
    /// only exists on [TermFrequency] && [TermPronunciation]
    fn _get_ipa_or_freq_headword_index(&self) -> Option<usize>;
    // Fields common to all or used by both, assumed to be present
    fn dictionary_index(&self) -> usize;
    fn index(&self) -> usize;
    /// gets the term's (`.dictionary, .dictionary_alias`)
    fn dictionary_and_alias(&self) -> (&str, &str);
}
impl IsTermType for TermType {
    /// generic for all variants
    fn dictionary_and_alias(&self) -> (&str, &str) {
        match &self {
            Self::Definition(m) => (&m.dictionary, &m.dictionary_alias),
            Self::Frequency(m) => (&m.dictionary, &m.dictionary_alias),
            Self::Pronunciation(m) => (&m.dictionary, &m.dictionary_alias),
        }
    }
    fn dictionary_index(&self) -> usize {
        match self {
            TermType::Definition(d) => d.dictionary_index,
            TermType::Pronunciation(p) => p.dictionary_index,
            TermType::Frequency(f) => f.dictionary_index,
        }
    }
    fn index(&self) -> usize {
        match self {
            TermType::Definition(d) => d.index,
            TermType::Pronunciation(p) => p.index,
            TermType::Frequency(f) => f.index,
        }
    }
    /// only exists on [TermFrequency] && [TermPronunciation]
    fn _get_ipa_or_freq_headword_index(&self) -> Option<usize> {
        match self {
            TermType::Pronunciation(p) => Some(p.headword_index),
            TermType::Frequency(f) => Some(f.headword_index),
            _ => None,
        }
    }
}
impl IsTermType for TermFrequency {
    fn dictionary_and_alias(&self) -> (&str, &str) {
        (&self.dictionary, &self.dictionary_alias)
    }
    fn dictionary_index(&self) -> usize {
        self.dictionary_index
    }
    fn index(&self) -> usize {
        self.index
    }
    fn _get_ipa_or_freq_headword_index(&self) -> Option<usize> {
        Some(self.headword_index)
    }
}
impl IsTermType for TermPronunciation {
    fn dictionary_and_alias(&self) -> (&str, &str) {
        (&self.dictionary, &self.dictionary_alias)
    }
    fn dictionary_index(&self) -> usize {
        self.dictionary_index
    }
    fn index(&self) -> usize {
        self.index
    }
    fn _get_ipa_or_freq_headword_index(&self) -> Option<usize> {
        Some(self.headword_index)
    }
}
impl TryFrom<TermType> for TermFrequency {
    type Error = TermTypeError;
    fn try_from(value: TermType) -> Result<Self, Self::Error> {
        match value {
            TermType::Frequency(f) => Ok(f),
            _ => Err(TermTypeError::TryFrom {
                value,
                target: "TermFrequency",
            }),
        }
    }
}
impl TryFrom<TermType> for TermDefinition {
    type Error = TermTypeError;
    fn try_from(value: TermType) -> Result<Self, Self::Error> {
        match value {
            TermType::Definition(d) => Ok(d),
            _ => Err(TermTypeError::TryFrom {
                value,
                target: "TermDefinition",
            }),
        }
    }
}
impl TryFrom<TermType> for TermPronunciation {
    type Error = TermTypeError;
    fn try_from(value: TermType) -> Result<Self, Self::Error> {
        match value {
            TermType::Pronunciation(p) => Ok(p),
            _ => Err(TermTypeError::TryFrom {
                value,
                target: "TermPronunciation",
            }),
        }
    }
}

pub type TermEnabledDictionaryMap = FastIndexMap<String, FindTermDictionary>;
pub type KanjiEnabledDictionaryMap = FastIndexMap<String, FindKanjiDictionary>;
#[derive(Clone, Debug, PartialEq)]
pub enum EnabledDictionaryMapType<'a> {
    Term(&'a TermEnabledDictionaryMap),
    Kanji(&'a KanjiEnabledDictionaryMap),
}
#[derive(Clone, Debug, PartialEq)]
pub struct ExistingEntry {
    pub index: usize,
    pub entry: InternalTermDictionaryEntry,
}
#[derive(Clone, Debug, PartialEq)]
pub struct InternalTermDictionaryEntryWithIndexes {
    pub index: usize,
    pub dictionary_entry: InternalTermDictionaryEntry,
    pub headword_indexes: Vec<usize>,
}

// never used
// #[derive(Clone, Debug)]
// struct TermReadingItem {
//     pub term: String,
//     pub reading: Option<String>,
// }
//
#[inline]
fn clamp_i128_to_i64(value: i128) -> i64 {
    value.clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

#[derive(Clone, Debug)]
pub struct FindTermsResult {
    pub dictionary_entries: Vec<TermDictionaryEntry>,
    pub original_text_length: i64,
}

pub type TextProcessorMap = FastIndexMap<&'static str, PreAndPostProcessorsWithId>;
pub type ReadingNormalizerMap = FastIndexMap<&'static str, ReadingNormalizer>;
#[derive(thiserror::Error, Debug)]
pub enum TranslatorError {
    #[error("Unsupported Language: {0}")]
    UnsupportedLanguage(String),
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct TermMetaHeadword {
    headword_index: usize,
    original_index: usize,
    pronunciations: Vec<TermPronunciation>,
    frequencies: Vec<TermFrequency>,
}

// never used
//type TermMetaHeadwordMap = IndexMap<String, IndexMap<String, Vec<TermMetaHeadword>>>;

#[cfg(test)]
mod tests {
    use super::*;
    use compact_str::CompactString;
    use deinflector::language_d::{TextProcessor, TextProcessorSetting, TextProcessorWithId};
    use smallvec::smallvec;

    fn make_pos_tag(name: &str, category: &str) -> DictionaryTag {
        DictionaryTag {
            name: name.to_string(),
            category: category.to_string(),
            order: 0,
            score: 0,
            content: vec![],
            dictionaries: vec![],
            redundant: false,
        }
    }

    fn make_def(
        dictionary: &str,
        id: &str,
        html: &str,
        sequences: Vec<i64>,
        headword_indices: Vec<usize>,
        is_primary: bool,
        tags: Vec<DictionaryTag>,
    ) -> TermDefinition {
        TermDefinition {
            id: id.to_string(),
            index: 0,
            headword_indices,
            dictionary: dictionary.to_string(),
            dictionary_index: 0,
            dictionary_alias: dictionary.to_string(),
            score: 0,
            frequency_order: 0,
            sequences,
            is_primary,
            tags,
            entries: vec![TermGlossaryContentGroup {
                html: CompactString::from(html),
            }],
        }
    }

    #[test]
    fn flag_redundant_definition_tags_resets_on_change_or_new_dictionary() {
        let mut defs = vec![
            make_def(
                "DictA",
                "1",
                "one",
                vec![1],
                vec![0],
                true,
                vec![make_pos_tag("v1", "partOfSpeech"), make_pos_tag("note", "misc")],
            ),
            // Same dict & same POS -> POS tag becomes redundant, misc stays non-redundant
            make_def(
                "DictA",
                "2",
                "two",
                vec![2],
                vec![0],
                true,
                vec![make_pos_tag("v1", "partOfSpeech"), make_pos_tag("note", "misc")],
            ),
            // Same dict & different POS -> not redundant
            make_def(
                "DictA",
                "3",
                "three",
                vec![3],
                vec![0],
                true,
                vec![make_pos_tag("n", "partOfSpeech")],
            ),
            // Different dict & same POS ("n") -> reset for new dict, not redundant
            make_def(
                "DictB",
                "4",
                "four",
                vec![4],
                vec![0],
                true,
                vec![make_pos_tag("n", "partOfSpeech")],
            ),
            // Same DictB & same POS ("n") -> redundant
            make_def(
                "DictB",
                "5",
                "five",
                vec![5],
                vec![0],
                true,
                vec![make_pos_tag("n", "partOfSpeech")],
            ),
        ];

        Translator::_flag_redundant_definition_tags(&mut defs);

        assert!(!defs[0].tags[0].redundant);
        assert!(!defs[0].tags[1].redundant);
        assert!(defs[1].tags[0].redundant);
        assert!(!defs[1].tags[1].redundant);
        assert!(!defs[2].tags[0].redundant);
        assert!(!defs[3].tags[0].redundant);
        assert!(defs[4].tags[0].redundant);
    }

    #[test]
    fn sort_term_dictionary_entry_simple_data_mut_sorts_frequencies_and_pronunciations_in_place() {
        let mut frequencies = vec![
            TermFrequency {
                index: 1,
                headword_index: 1,
                dictionary: "F".into(),
                dictionary_index: 0,
                dictionary_alias: "F".into(),
                has_reading: true,
                frequency: 100,
                display_value: None,
                display_value_parsed: false,
            },
            TermFrequency {
                index: 2,
                headword_index: 0,
                dictionary: "F2".into(),
                dictionary_index: 1,
                dictionary_alias: "F2".into(),
                has_reading: true,
                frequency: 200,
                display_value: None,
                display_value_parsed: false,
            },
            TermFrequency {
                index: 0,
                headword_index: 0,
                dictionary: "F".into(),
                dictionary_index: 0,
                dictionary_alias: "F".into(),
                has_reading: true,
                frequency: 50,
                display_value: None,
                display_value_parsed: false,
            },
        ];

        Translator::_sort_term_dictionary_entry_simple_data_mut(&mut frequencies);
        assert_eq!(frequencies[0].frequency, 50);
        assert_eq!(frequencies[1].frequency, 200);
        assert_eq!(frequencies[2].frequency, 100);

        let mut pronunciations = vec![
            TermPronunciation {
                index: 2,
                headword_index: 0,
                dictionary: "P".into(),
                dictionary_index: 1,
                dictionary_alias: "P".into(),
                pronunciations: vec![],
            },
            TermPronunciation {
                index: 0,
                headword_index: 0,
                dictionary: "P0".into(),
                dictionary_index: 0,
                dictionary_alias: "P0".into(),
                pronunciations: vec![],
            },
            TermPronunciation {
                index: 1,
                headword_index: 1,
                dictionary: "P0".into(),
                dictionary_index: 0,
                dictionary_alias: "P0".into(),
                pronunciations: vec![],
            },
        ];

        Translator::_sort_term_dictionary_entry_simple_data_mut(&mut pronunciations);
        assert_eq!(pronunciations[0].index, 0);
        assert_eq!(pronunciations[1].index, 2);
        assert_eq!(pronunciations[2].index, 1);
    }

    #[test]
    fn add_term_definitions_deduplicates_and_mutates_in_place() {
        let mut definitions = Vec::new();
        let mut definitions_map = FastIndexMap::default();
        let mut tag_aggregator = TranslatorTagAggregator::default();

        let batch1 = vec![make_def(
            "JMdict",
            "id1",
            "to eat",
            vec![10],
            vec![0],
            false,
            vec![],
        )];
        Translator::_add_term_definitions(
            &mut definitions,
            &mut definitions_map,
            &batch1,
            &[2, 5],
            &mut tag_aggregator,
        );

        let batch2 = vec![
            // Duplicate (dictionary, entries): merges is_primary, sequences, and mapped headword_indices
            make_def("JMdict", "id2", "to eat", vec![10, 20], vec![1], true, vec![]),
            // Distinct entries: appended separately
            make_def("JMdict", "id3", "to consume", vec![30], vec![0], false, vec![]),
        ];
        Translator::_add_term_definitions(
            &mut definitions,
            &mut definitions_map,
            &batch2,
            &[2, 5],
            &mut tag_aggregator,
        );

        assert_eq!(definitions.len(), 2);
        assert!(definitions[0].is_primary);
        assert_eq!(definitions[0].sequences, vec![10, 20]);
        assert_eq!(definitions[0].headword_indices, vec![2, 5]);
        assert_eq!(definitions[1].headword_indices, vec![2]);
    }

    #[test]
    fn add_unique_simple_preserves_order_for_small_and_large_slices() {
        let mut small = vec![1, 2, 3];
        Translator::_add_unique_simple(&mut small, &[2, 4, 1, 5, 4]);
        assert_eq!(small, vec![1, 2, 3, 4, 5]);

        let mut large: Vec<usize> = (0..12).collect();
        let more: Vec<usize> = (8..20).collect();
        Translator::_add_unique_simple(&mut large, &more);
        assert_eq!(large, (0..20).collect::<Vec<_>>());
    }

    #[test]
    fn get_text_variants_skips_noop_rule_chains_and_merges_mutations() {
        fn maybe_lower(text: &str, setting: TextProcessorSetting) -> String {
            match setting {
                TextProcessorSetting::Bool(true) => text.to_lowercase(),
                _ => text.to_string(),
            }
        }
        fn strip_bang(text: &str, setting: TextProcessorSetting) -> String {
            match setting {
                TextProcessorSetting::Bool(true) => text.trim_end_matches('!').to_string(),
                _ => text.to_string(),
            }
        }

        const OPTS: [TextProcessorSetting; 2] =
            [TextProcessorSetting::Bool(false), TextProcessorSetting::Bool(true)];
        let processors = [
            TextProcessorWithId {
                id: "lower",
                processor: TextProcessor {
                    name: "Lower",
                    description: "",
                    options: &OPTS,
                    process: maybe_lower,
                },
            },
            TextProcessorWithId {
                id: "stripBang",
                processor: TextProcessor {
                    name: "Strip Bang",
                    description: "",
                    options: &OPTS,
                    process: strip_bang,
                },
            },
        ];

        let mut cache = TextCache::default();
        let variants = Translator::_get_text_variants("Test!", &processors, vec![], &mut cache);

        // Unchanged variant must carry an empty rule chain
        assert_eq!(
            variants.get("Test!").unwrap(),
            &vec![TextProcessorRuleChainCandidate::new()]
        );
        // Only lowercased keeps ["lower"]
        let lower_only: Vec<TextProcessorRuleChainCandidate> =
            vec![smallvec![CompactString::from("lower")]];
        assert_eq!(variants.get("test!").unwrap(), &lower_only);
        // Only stripped keeps ["stripBang"]
        let strip_only: Vec<TextProcessorRuleChainCandidate> =
            vec![smallvec![CompactString::from("stripBang")]];
        assert_eq!(variants.get("Test").unwrap(), &strip_only);
        // Both applied yields ["lower", "stripBang"]
        let both: Vec<TextProcessorRuleChainCandidate> = vec![smallvec![
            CompactString::from("lower"),
            CompactString::from("stripBang")
        ]];
        assert_eq!(variants.get("test").unwrap(), &both);
    }

    struct DummyDb;

    impl DictionaryService for DummyDb {
        fn get_settings(&self) -> Result<Option<Vec<u8>>, Box<crate::database::DictionaryDatabaseError>> {
            Ok(None)
        }
        fn set_settings(&self, _blob: &[u8]) -> Result<(), Box<crate::database::DictionaryDatabaseError>> {
            Ok(())
        }
        fn get_dictionary_summaries(
            &self,
        ) -> Result<Vec<crate::database::DictionarySummary>, Box<crate::database::DictionaryDatabaseError>>
        {
            Ok(vec![])
        }
        fn remove_dictionary_by_name(
            &self,
            _name: &str,
        ) -> Result<(), Box<crate::database::DictionaryDatabaseError>> {
            Ok(())
        }
        fn frequency_dictionary_stats(
            &self,
        ) -> Result<indexmap::IndexMap<String, u32>, Box<crate::database::DictionaryDatabaseError>>
        {
            Ok(indexmap::IndexMap::new())
        }
        fn find_tag_meta_bulk(
            &self,
            queries: &[GenericQueryRequest],
        ) -> Result<Vec<Option<DatabaseTag>>, Box<crate::database::DictionaryDatabaseError>> {
            Ok(vec![None; queries.len()])
        }
        fn find_term_meta_bulk(
            &self,
            _keys: &indexmap::IndexSet<String>,
            _enabled_dictionaries: &dyn DictionarySet,
        ) -> Result<Vec<DatabaseTermMeta>, Box<crate::database::DictionaryDatabaseError>> {
            Ok(vec![])
        }
        fn find_terms_exact_bulk(
            &self,
            _terms: &[TermExactQueryRequest],
            _enabled_dictionaries: &dyn DictionarySet,
        ) -> Result<Vec<TermEntry>, Box<crate::database::DictionaryDatabaseError>> {
            Ok(vec![])
        }
        fn find_terms_by_sequence_bulk(
            &self,
            _queries: Vec<GenericQueryRequest>,
        ) -> Result<Vec<TermEntry>, Box<crate::database::DictionaryDatabaseError>> {
            Ok(vec![])
        }
        fn find_terms_bulk(
            &self,
            _term_list: &[String],
            _dictionaries: &dyn DictionarySet,
            _match_type: TermSourceMatchType,
        ) -> Result<Vec<TermEntry>, Box<crate::database::DictionaryDatabaseError>> {
            Ok(vec![])
        }
    }

    fn make_sort_entry(
        term: &str,
        inflection_len: usize,
        frequencies: Vec<TermFrequency>,
    ) -> InternalTermDictionaryEntry {
        let rules: SmallVec<[CompactString; 4]> = (0..inflection_len)
            .map(|i| CompactString::from(format!("r{i}")))
            .collect();
        let inflection_rule_chain_candidates = if rules.is_empty() {
            vec![]
        } else {
            vec![InternalInflectionRuleChainCandidate {
                source: InflectionSource::Algorithm,
                inflection_rules: rules,
            }]
        };
        InternalTermDictionaryEntry {
            entry_type: TermSourceMatchSource::Term,
            is_primary: true,
            text_processor_rule_chain_candidates: vec![],
            inflection_rule_chain_candidates,
            score: 0,
            frequency_order: 0,
            dictionary_alias: "wty-de-en".into(),
            dictionary_index: 0,
            source_term_exact_match_count: 0,
            match_primary_reading: false,
            max_original_text_length: "gehört".len(),
            headwords: vec![TermHeadword {
                index: 0,
                term: term.to_string(),
                reading: term.to_string(),
                sources: vec![],
                tags: vec![],
                word_classes: vec![],
            }],
            definitions: vec![],
            pronunciations: vec![],
            frequencies,
        }
    }

    fn make_freq(dict: &str, freq: i64) -> TermFrequency {
        TermFrequency {
            index: 0,
            headword_index: 0,
            dictionary: dict.to_string(),
            dictionary_index: 0,
            dictionary_alias: dict.to_string(),
            has_reading: false,
            frequency: freq,
            display_value: None,
            display_value_parsed: false,
        }
    }

    #[test]
    fn sort_ignores_raw_frequencies_when_no_sort_frequency_dictionary_is_selected() {
        let translator = Translator::new(Arc::new(DummyDb));
        let mut entries = vec![
            make_sort_entry(
                "hören",
                1,
                vec![
                    make_freq("yzk-freq-de-v3", 100),
                    make_freq("Leipzig German (Germany) Web", 1741),
                ],
            ),
            make_sort_entry(
                "hörnen",
                2,
                vec![make_freq("yzk-freq-de-v3", 32951)],
            ),
            make_sort_entry(
                "gehören",
                1,
                vec![
                    make_freq("Leipzig German (Germany) Web", 479),
                    make_freq("yzk-freq-de-v3", 686),
                ],
            ),
        ];

        translator._sort_term_dictionary_entries(&mut entries);

        let ordered: Vec<&str> = entries
            .iter()
            .map(|e| e.headwords[0].term.as_str())
            .collect();
        assert_eq!(ordered, vec!["gehören", "hören", "hörnen"]);
    }

    #[test]
    fn update_sort_frequencies_supports_rank_and_occurrence_orders() {
        let translator = Translator::new(Arc::new(DummyDb));
        let base = vec![
            make_sort_entry(
                "gehören",
                1,
                vec![make_freq("yzk-freq-de-v3", 686)],
            ),
            make_sort_entry(
                "unranked",
                1,
                vec![make_freq("OtherFreqDict", 1)],
            ),
            make_sort_entry(
                "hören",
                1,
                vec![make_freq("yzk-freq-de-v3", 100)],
            ),
        ];

        // Ascending (Rank-based): smaller value first, missing last
        let mut asc = base.clone();
        Translator::_update_sort_frequencies(&mut asc, "yzk-freq-de-v3", true);
        translator._sort_term_dictionary_entries(&mut asc);
        let asc_terms: Vec<&str> = asc.iter().map(|e| e.headwords[0].term.as_str()).collect();
        assert_eq!(asc_terms, vec!["hören", "gehören", "unranked"]);

        // Descending (Occurrence-based): larger value first, missing last
        let mut desc = base;
        Translator::_update_sort_frequencies(&mut desc, "yzk-freq-de-v3", false);
        translator._sort_term_dictionary_entries(&mut desc);
        let desc_terms: Vec<&str> = desc.iter().map(|e| e.headwords[0].term.as_str()).collect();
        assert_eq!(desc_terms, vec!["gehören", "hören", "unranked"]);
    }

    #[test]
    fn sort_compares_headword_char_count_not_utf8_byte_length() {
        let translator = Translator::new(Arc::new(DummyDb));

        // "groß" is 5 UTF-8 bytes / 4 chars; "klein" is 5 UTF-8 bytes / 5 chars.
        let mut a = vec![
            make_sort_entry("groß", 0, vec![]),
            make_sort_entry("klein", 0, vec![]),
        ];
        translator._sort_term_dictionary_entries(&mut a);
        assert_eq!(a[0].headwords[0].term, "klein");
        assert_eq!(a[1].headwords[0].term, "groß");

        // "weißen" is 7 UTF-8 bytes / 6 chars; "wissen" is 6 UTF-8 bytes / 6 chars.
        // Same char length -> lexicographical ascending ("weißen" < "wissen").
        let mut b = vec![
            make_sort_entry("wissen", 0, vec![]),
            make_sort_entry("weißen", 0, vec![]),
        ];
        translator._sort_term_dictionary_entries(&mut b);
        assert_eq!(b[0].headwords[0].term, "weißen");
        assert_eq!(b[1].headwords[0].term, "wissen");
    }

    #[test]
    fn create_entry_uses_dictionary_priority_index_not_query_index() {
        let mut enabled = FastIndexMap::default();
        enabled.insert(
            "DictFirst".to_string(),
            FindTermDictionary {
                index: 0,
                alias: "DictFirst".to_string(),
                allow_secondary_searches: false,
                parts_of_speech_filter: true,
                use_deinflections: true,
            },
        );
        enabled.insert(
            "DictSecond".to_string(),
            FindTermDictionary {
                index: 1,
                alias: "DictSecond".to_string(),
                allow_secondary_searches: false,
                parts_of_speech_filter: true,
                use_deinflections: true,
            },
        );

        let make_db_entry = |dict: &str, query_idx: usize| TermEntry {
            id: format!("id-{dict}"),
            index: query_idx,
            match_type: TermSourceMatchType::Exact,
            match_source: TermSourceMatchSource::Term,
            term: "test".to_string(),
            reading: "".to_string(),
            definition_tags: vec![],
            term_tags: vec![],
            rules: vec![],
            definitions: vec![TermGlossaryGroupType::Content(TermGlossaryContentGroup {
                html: CompactString::from("def"),
            })],
            score: 0,
            dictionary: dict.to_string(),
            sequence: 0,
        };

        let mut agg = TranslatorTagAggregator::default();
        let entry_first = Translator::_create_internal_term_dictionary_entry_from_database_entry(
            make_db_entry("DictFirst", 99),
            "test",
            "test",
            "test",
            vec![],
            vec![],
            true,
            &enabled,
            &mut agg,
            "",
        );
        let entry_second = Translator::_create_internal_term_dictionary_entry_from_database_entry(
            make_db_entry("DictSecond", 0),
            "test",
            "test",
            "test",
            vec![],
            vec![],
            true,
            &enabled,
            &mut agg,
            "",
        );

        assert_eq!(entry_first.dictionary_index, 0);
        assert_eq!(entry_first.definitions[0].dictionary_index, 0);
        assert_eq!(entry_second.dictionary_index, 1);
        assert_eq!(entry_second.definitions[0].dictionary_index, 1);
    }

    #[test]
    fn get_dictionary_entries_persists_merged_inflection_rule_chains() {
        let mut enabled = FastIndexMap::default();
        enabled.insert(
            "wty-de-en".to_string(),
            FindTermDictionary {
                index: 0,
                alias: "wty-de-en".to_string(),
                allow_secondary_searches: false,
                parts_of_speech_filter: true,
                use_deinflections: true,
            },
        );

        let db_entry = TermEntry {
            id: "entry-gehoeren".to_string(),
            index: 0,
            match_type: TermSourceMatchType::Exact,
            match_source: TermSourceMatchSource::Term,
            term: "gehören".to_string(),
            reading: "".to_string(),
            definition_tags: vec![],
            term_tags: vec![],
            rules: vec!["v".to_string()],
            definitions: vec![TermGlossaryGroupType::Content(TermGlossaryContentGroup {
                html: CompactString::from("to belong"),
            })],
            score: 0,
            dictionary: "wty-de-en".to_string(),
            sequence: 0,
        };

        let mut d1 = Translator::_create_deinflection(
            "gehört",
            "gehört",
            "gehören",
            0,
            vec![],
            vec![InternalInflectionRuleChainCandidate {
                source: InflectionSource::Algorithm,
                inflection_rules: smallvec![CompactString::from("past participle")],
            }],
        );
        d1.database_entries.push(db_entry.clone());

        let mut d2 = Translator::_create_deinflection(
            "gehört",
            "gehört",
            "gehören",
            0,
            vec![],
            vec![
                InternalInflectionRuleChainCandidate {
                    source: InflectionSource::Dictionary,
                    inflection_rules: smallvec![CompactString::from("past participle")],
                },
                InternalInflectionRuleChainCandidate {
                    source: InflectionSource::Dictionary,
                    inflection_rules: smallvec![CompactString::from("third-person singular")],
                },
            ],
        );
        d2.database_entries.push(db_entry);

        let mut agg = TranslatorTagAggregator::default();
        let result =
            Translator::_get_dictionary_entries(&[d1, d2], &enabled, &mut agg, "");

        assert_eq!(result.dictionary_entries.len(), 1);
        let chains = &result.dictionary_entries[0].inflection_rule_chain_candidates;
        assert_eq!(chains.len(), 2);
        assert_eq!(chains[0].source, InflectionSource::Both);
        assert_eq!(
            chains[0].inflection_rules.as_slice(),
            &[CompactString::from("past participle")]
        );
        assert_eq!(chains[1].source, InflectionSource::Dictionary);
        assert_eq!(
            chains[1].inflection_rules.as_slice(),
            &[CompactString::from("third-person singular")]
        );
    }

    fn make_test_dict_map() -> FindTermDictionaryMap {
        let mut enabled = FastIndexMap::default();
        enabled.insert(
            "wty-de-en".to_string(),
            FindTermDictionary {
                index: 0,
                alias: "wty-de-en".to_string(),
                allow_secondary_searches: false,
                parts_of_speech_filter: true,
                use_deinflections: true,
            },
        );
        enabled
    }

    fn make_deinflection_entry(term: &str, form_of: &str, rules: &[&str]) -> TermEntry {
        TermEntry {
            id: format!("deinf-{term}-{form_of}"),
            index: 0,
            match_type: TermSourceMatchType::Exact,
            match_source: TermSourceMatchSource::Term,
            term: term.to_string(),
            reading: String::new(),
            definition_tags: vec![],
            term_tags: vec![],
            rules: vec![],
            definitions: vec![TermGlossaryGroupType::Deinflection(
                TermGlossaryDeinflection {
                    form_of: CompactString::from(form_of),
                    rules: rules.iter().map(|s| CompactString::from(*s)).collect(),
                },
            )],
            score: 0,
            dictionary: "wty-de-en".to_string(),
            sequence: 0,
        }
    }

    fn make_content_entry(term: &str) -> TermEntry {
        TermEntry {
            id: format!("entry-{term}"),
            index: 0,
            match_type: TermSourceMatchType::Exact,
            match_source: TermSourceMatchSource::Term,
            term: term.to_string(),
            reading: String::new(),
            definition_tags: vec![],
            term_tags: vec![],
            rules: vec![],
            definitions: vec![TermGlossaryGroupType::Content(TermGlossaryContentGroup {
                html: CompactString::from("def"),
            })],
            score: 0,
            dictionary: "wty-de-en".to_string(),
            sequence: 0,
        }
    }

    #[test]
    fn collect_dictionary_deinflections_prunes_longer_chained_when_direct_exists() {
        let enabled = make_test_dict_map();

        let mut direct = Translator::_create_deinflection(
            "anderen",
            "anderen",
            "anderen",
            0,
            vec![],
            vec![InternalInflectionRuleChainCandidate {
                source: InflectionSource::Algorithm,
                inflection_rules: smallvec![],
            }],
        );
        direct
            .database_entries
            .push(make_deinflection_entry("anderen", "anderer", &["dative plural strong"]));

        let mut chained = Translator::_create_deinflection(
            "anderen",
            "anderen",
            "andere",
            0,
            vec![],
            vec![InternalInflectionRuleChainCandidate {
                source: InflectionSource::Algorithm,
                inflection_rules: smallvec![CompactString::from("adjective declension")],
            }],
        );
        chained.database_entries.push(make_deinflection_entry(
            "andere",
            "anderer",
            &["nominative singular weak all-gender"],
        ));

        let out = Translator::_collect_dictionary_deinflections(&[direct, chained], &enabled);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].deinflected_text, "anderer");
        assert_eq!(out[0].inflection_rule_chain_candidates.len(), 1);
        assert_eq!(
            out[0].inflection_rule_chain_candidates[0].source,
            InflectionSource::Dictionary
        );
        assert_eq!(
            out[0].inflection_rule_chain_candidates[0]
                .inflection_rules
                .as_slice(),
            &[CompactString::from("dative plural strong")]
        );
    }

    #[test]
    fn collect_dictionary_deinflections_keeps_chained_when_no_shorter_path() {
        let enabled = make_test_dict_map();

        let mut chained = Translator::_create_deinflection(
            "aufgemacht",
            "aufgemacht",
            "intermediate",
            0,
            vec![],
            vec![InternalInflectionRuleChainCandidate {
                source: InflectionSource::Algorithm,
                inflection_rules: smallvec![CompactString::from("adjective declension")],
            }],
        );
        chained.database_entries.push(make_deinflection_entry(
            "intermediate",
            "aufmachen",
            &["past participle"],
        ));

        let out = Translator::_collect_dictionary_deinflections(&[chained], &enabled);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].deinflected_text, "aufmachen");
        assert_eq!(
            out[0].inflection_rule_chain_candidates[0].source,
            InflectionSource::Both
        );
        assert_eq!(
            out[0].inflection_rule_chain_candidates[0]
                .inflection_rules
                .as_slice(),
            &[
                CompactString::from("adjective declension"),
                CompactString::from("past participle"),
            ]
        );
    }

    #[test]
    fn collect_dictionary_deinflections_prunes_round_trip_chained() {
        let enabled = make_test_dict_map();

        let mut round_trip = Translator::_create_deinflection(
            "anderer",
            "anderer",
            "ander",
            0,
            vec![],
            vec![InternalInflectionRuleChainCandidate {
                source: InflectionSource::Algorithm,
                inflection_rules: smallvec![CompactString::from("adjective declension")],
            }],
        );
        round_trip.database_entries.push(make_deinflection_entry(
            "ander",
            "anderer",
            &["masculine nominative singular"],
        ));

        let out = Translator::_collect_dictionary_deinflections(&[round_trip], &enabled);
        assert!(out.is_empty());
    }

    #[test]
    fn collect_dictionary_deinflections_keeps_direct_dict_alongside_exact_match() {
        let enabled = make_test_dict_map();

        let mut exact = Translator::_create_deinflection(
            "machen",
            "machen",
            "machen",
            0,
            vec![],
            vec![InternalInflectionRuleChainCandidate {
                source: InflectionSource::Algorithm,
                inflection_rules: smallvec![],
            }],
        );
        exact.database_entries.push(make_content_entry("machen"));
        exact.database_entries.push(make_deinflection_entry(
            "machen",
            "machen",
            &["plural present"],
        ));

        let out = Translator::_collect_dictionary_deinflections(&[exact], &enabled);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].deinflected_text, "machen");
        assert_eq!(
            out[0].inflection_rule_chain_candidates[0].source,
            InflectionSource::Dictionary
        );
    }

    #[test]
    fn filter_dictionary_deinflections_filters_non_verbs_when_dict_has_verb_pos() {
        let translator = Translator::new(Arc::new(DummyDb));
        let enabled = make_test_dict_map();

        let mut sein_verb = make_content_entry("sein");
        sein_verb.id = "sein-verb".to_string();
        sein_verb.rules = vec!["v".to_string()];

        let mut sein_det = make_content_entry("sein");
        sein_det.id = "sein-det".to_string();
        sein_det.rules = vec![];

        let mut d = Translator::_create_deinflection(
            "wäre",
            "wäre",
            "sein",
            0,
            vec![],
            vec![InternalInflectionRuleChainCandidate {
                source: InflectionSource::Dictionary,
                inflection_rules: smallvec![CompactString::from(
                    "first/third-person singular subjunctive II"
                )],
            }],
        );
        d.database_entries = vec![sein_verb, sein_det];

        let mut slice = vec![d];
        translator._filter_dictionary_deinflections_by_inferred_pos("de", &mut slice, &enabled);

        assert_eq!(slice[0].database_entries.len(), 1);
        assert_eq!(slice[0].database_entries[0].id, "sein-verb");
    }

    #[test]
    fn filter_dictionary_deinflections_keeps_entries_when_dict_lacks_pos_tags() {
        let translator = Translator::new(Arc::new(DummyDb));
        let enabled = make_test_dict_map();

        let mut e1 = make_content_entry("sein");
        e1.id = "untagged-1".to_string();
        let mut e2 = make_content_entry("sein");
        e2.id = "untagged-2".to_string();

        let mut d = Translator::_create_deinflection(
            "wäre",
            "wäre",
            "sein",
            0,
            vec![],
            vec![InternalInflectionRuleChainCandidate {
                source: InflectionSource::Dictionary,
                inflection_rules: smallvec![CompactString::from("preterite")],
            }],
        );
        d.database_entries = vec![e1, e2];

        let mut slice = vec![d];
        translator._filter_dictionary_deinflections_by_inferred_pos("de", &mut slice, &enabled);

        assert_eq!(slice[0].database_entries.len(), 2);
    }

    #[test]
    fn filter_dictionary_deinflections_isolates_per_dictionary_and_respects_flag() {
        let translator = Translator::new(Arc::new(DummyDb));
        let mut enabled = make_test_dict_map();
        enabled.insert(
            "untagged-dict".to_string(),
            FindTermDictionary {
                index: 1,
                alias: "untagged-dict".to_string(),
                allow_secondary_searches: false,
                parts_of_speech_filter: true,
                use_deinflections: true,
            },
        );

        let mut a_verb = make_content_entry("sein");
        a_verb.id = "a-verb".to_string();
        a_verb.rules = vec!["v".to_string()];

        let mut a_det = make_content_entry("sein");
        a_det.id = "a-det".to_string();
        a_det.rules = vec![];

        let mut b_untagged = make_content_entry("sein");
        b_untagged.id = "b-untagged".to_string();
        b_untagged.dictionary = "untagged-dict".to_string();

        let mut d = Translator::_create_deinflection(
            "wäre",
            "wäre",
            "sein",
            0,
            vec![],
            vec![InternalInflectionRuleChainCandidate {
                source: InflectionSource::Dictionary,
                inflection_rules: smallvec![CompactString::from("subjunctive II")],
            }],
        );
        d.database_entries = vec![a_verb.clone(), a_det.clone(), b_untagged.clone()];

        let mut slice = vec![d];
        translator._filter_dictionary_deinflections_by_inferred_pos("de", &mut slice, &enabled);

        let ids: Vec<&str> = slice[0]
            .database_entries
            .iter()
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(ids, vec!["a-verb", "b-untagged"]);

        // Now disable parts_of_speech_filter on wty-de-en
        enabled.get_mut("wty-de-en").unwrap().parts_of_speech_filter = false;
        let mut d2 = Translator::_create_deinflection(
            "wäre",
            "wäre",
            "sein",
            0,
            vec![],
            vec![InternalInflectionRuleChainCandidate {
                source: InflectionSource::Dictionary,
                inflection_rules: smallvec![CompactString::from("subjunctive II")],
            }],
        );
        d2.database_entries = vec![a_verb, a_det, b_untagged];
        let mut slice2 = vec![d2];
        translator._filter_dictionary_deinflections_by_inferred_pos("de", &mut slice2, &enabled);
        assert_eq!(slice2[0].database_entries.len(), 3);
    }

    #[test]
    fn filter_dictionary_deinflections_skips_non_verbal_rules() {
        let translator = Translator::new(Arc::new(DummyDb));
        let enabled = make_test_dict_map();

        for rule in [
            "accusative first-person singular personal pronoun",
            "comparative",
            "dative plural strong",
        ] {
            let mut verb_entry = make_content_entry("test");
            verb_entry.id = "v".to_string();
            verb_entry.rules = vec!["v".to_string()];

            let mut non_verb = make_content_entry("test");
            non_verb.id = "other".to_string();
            non_verb.rules = vec![];

            let mut d = Translator::_create_deinflection(
                "x",
                "x",
                "test",
                0,
                vec![],
                vec![InternalInflectionRuleChainCandidate {
                    source: InflectionSource::Dictionary,
                    inflection_rules: smallvec![CompactString::from(rule)],
                }],
            );
            d.database_entries = vec![verb_entry, non_verb];

            let mut slice = vec![d];
            translator._filter_dictionary_deinflections_by_inferred_pos("de", &mut slice, &enabled);
            assert_eq!(
                slice[0].database_entries.len(),
                2,
                "Rule {rule:?} must not filter out non-verb entries"
            );
        }
    }
}
