//! Core language transformation engine, rule definitions, condition flags, and trace types.

use std::{
    borrow::Cow,
    fmt::Display,
    sync::{Arc, LazyLock},
};

use compact_str::CompactString;
use derive_more::Debug;
use fancy_regex::Regex;
use indexmap::IndexMap;
use rapidhash::HashMapExt as _;
use serde::{Deserialize, Deserializer, Serialize};
use smallvec::SmallVec;
use snafu::ResultExt;

use crate::{
    FastHashMap, FastIndexMap,
    de::de_transforms::SEPARABLE_PREFIXES,
    descriptors::{JapanesePreProcessors, LanguageDescriptor, PreAndPostProcessors},
    en::en_transforms::{PARTICLES_DISJUNCTION, PHRASAL_VERB_WORD_DISJUNCTION},
    ja::ja_transforms::JAPANESE_TRANSFORMS_DESCRIPTOR,
    ja::japanese::is_string_partially_japanese,
    text_preprocessors::{
        ALPHABETIC_TO_HIRAGANA, ALPHANUMERIC_WIDTH_VARIANTS, COLLAPSE_EMPHATIC_SEQUENCES,
        CONVERT_HALF_WIDTH_CHARACTERS, CONVERT_HIRAGANA_TO_KATAKANA,
        NORMALIZE_COMBINING_CHARACTERS,
    },
};

#[inline]
fn is_german_letter(c: char) -> bool {
    c.is_ascii_alphabetic() || matches!(c, 'ä' | 'ö' | 'ü' | 'ß' | 'Ä' | 'Ö' | 'Ü' | 'ẞ')
}

#[inline]
fn is_es_accented_stem(stem: &str) -> bool {
    if stem.is_ascii() {
        return false;
    }
    let mut chars = stem.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if first.is_whitespace() {
        return false;
    }
    let mut has_accent = false;
    for c in chars {
        if c.is_whitespace() {
            return false;
        }
        if matches!(c, 'á' | 'é' | 'í' | 'ó' | 'ú') {
            has_accent = true;
        }
    }
    has_accent
}

fn match_es_pronominal(text: &str) -> Option<&str> {
    if !(text.ends_with("ar") || text.ends_with("er") || text.ends_with("ir")) {
        return None;
    }
    if !text.chars().any(char::is_whitespace) {
        return None;
    }
    let after_pron = ["me", "te", "se", "nos", "os"]
        .into_iter()
        .find_map(|p| text.strip_prefix(p))?;
    let trimmed = after_pron.trim_start_matches(char::is_whitespace);
    // Must have consumed at least 1 whitespace character and end in `\w+(ar|er|ir)`
    if trimmed.len() == after_pron.len() || trimmed.len() <= 2 {
        return None;
    }
    let stem = &trimmed[..trimmed.len() - 2];
    if stem.chars().all(|c| c.is_alphanumeric() || c == '_') {
        Some(trimmed)
    } else {
        None
    }
}

fn match_es_accented_double_enclitic(text: &str) -> Option<&str> {
    if text.is_ascii() {
        return None;
    }
    for dir in ["los", "las", "lo", "la"] {
        if let Some(before_dir) = text.strip_suffix(dir) {
            for ind in ["nos", "me", "te", "se", "os"] {
                if let Some(stem) = before_dir.strip_suffix(ind) {
                    if is_es_accented_stem(stem) {
                        return Some(stem);
                    }
                }
            }
        }
    }
    None
}

fn match_es_accented_single_enclitic(text: &str) -> Option<&str> {
    if text.is_ascii() {
        return None;
    }
    for enclitic in ["nos", "los", "las", "les", "me", "te", "se", "os", "lo", "la", "le"] {
        if let Some(stem) = text.strip_suffix(enclitic) {
            if is_es_accented_stem(stem) {
                return Some(stem);
            }
        }
    }
    None
}

fn match_es_short_imperative_enclitic(text: &str) -> Option<&str> {
    for enclitic in ["nos", "los", "las", "les", "me", "te", "se", "os", "lo", "la", "le"] {
        if let Some(stem) = text.strip_suffix(enclitic) {
            if matches!(stem, "di" | "haz" | "pon" | "ten" | "ven" | "sal" | "ve") {
                return Some(stem);
            }
        }
    }
    None
}

const DE_SEPARATED_PREFIX_MAX_MIDDLE_WORDS: usize = 5;

fn is_de_clause_punctuation(c: char) -> bool {
    matches!(
        c,
        ',' | '.' | ';' | ':' | '!' | '?' | '—' | '–' | '(' | ')' | '[' | ']' | '"' | '„' | '“'
            | '\n' | '\r'
    )
}

fn is_de_clause_conjunction(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "und"
            | "oder"
            | "aber"
            | "denn"
            | "sondern"
            | "weil"
            | "dass"
            | "daß"
            | "obwohl"
            | "wenn"
            | "als"
            | "ob"
            | "bevor"
            | "nachdem"
            | "während"
            | "damit"
            | "sodass"
    )
}

fn match_de_separated_prefix<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let without_prefix = text.strip_suffix(prefix)?.strip_suffix(' ')?;
    let (verb, middle) = without_prefix.split_once(' ')?;
    if verb.is_empty() || !verb.chars().all(is_german_letter) {
        return None;
    }
    if middle.chars().any(is_de_clause_punctuation) {
        return None;
    }
    let mut middle_word_count = 0usize;
    for word in middle.split_whitespace() {
        middle_word_count += 1;
        if middle_word_count > DE_SEPARATED_PREFIX_MAX_MIDDLE_WORDS {
            return None;
        }
        if is_de_clause_conjunction(word) {
            return None;
        }
    }
    if middle_word_count == 0 {
        return None;
    }
    Some(verb)
}

fn match_de_basic_past_participle<'a>(text: &'a str, ending: &str) -> Option<&'a str> {
    let stem = text.strip_prefix("ge")?.strip_suffix(ending)?;
    if !stem.is_empty() && stem.chars().all(is_german_letter) {
        Some(stem)
    } else {
        None
    }
}

fn match_de_separable_past_participle<'a>(text: &'a str, ending: &str) -> Option<(&'static str, &'a str)> {
    let without_ending = text.strip_suffix(ending)?;
    if !without_ending.contains("ge") {
        return None;
    }
    for &prefix in SEPARABLE_PREFIXES {
        if let Some(after_prefix) = without_ending.strip_prefix(prefix) {
            if let Some(stem) = after_prefix.strip_prefix("ge") {
                if !stem.is_empty() && stem.chars().all(is_german_letter) {
                    return Some((prefix, stem));
                }
            }
        }
    }
    None
}

fn match_stem_change(
    text: &str,
    stem: &str,
    endings: &[&'static str],
    ascii_lower_only: bool,
) -> bool {
    if !stem.is_ascii() && text.is_ascii() {
        return false;
    }
    for &ending in endings {
        let Some(stem_part) = text.strip_suffix(ending) else {
            continue;
        };
        if let Some(pos) = stem_part.rfind(stem) {
            let tail = &stem_part[pos + stem.len()..];
            let valid = if ascii_lower_only {
                tail.bytes().all(|b| b.is_ascii_lowercase())
            } else {
                tail.chars().all(char::is_lowercase)
            };
            if valid {
                return true;
            }
        }
    }
    false
}

/// Fast matcher for a [`Rule`] or [`InternalRule`], avoiding regex compilation and runtime
/// regex evaluation for literal affixes, stem-changing rules, and language-specific patterns.
///
/// Prefer the native variants over [`RuleMatcher::Regex`] when adding new language rules so
/// [`TransformIndex`] can bucket rules by last/first character for O(1) dispatch.
#[derive(Debug, Clone)]
pub enum RuleMatcher {
    /// Matches a literal trailing suffix.
    Suffix(CompactString),
    /// Matches a literal leading prefix.
    Prefix(CompactString),
    /// Matches an exact whole string.
    WholeWord(CompactString),
    /// Zero-regex matcher for `{stem}([a-z]*|\p{Ll}*){ending}$` stem-change rules.
    StemChange {
        /// Inflected stem substring to locate.
        stem: &'static str,
        /// Permitted literal endings (including `""` for endingless stem/umlaut rules).
        endings: SmallVec<[&'static str; 6]>,
        /// Restrict intervening characters between `stem` and ending to ASCII lowercase (`[a-z]*`).
        ascii_lower_only: bool,
    },
    /// Zero-regex matcher for Spanish `^(me|te|se|nos|os)\s+(\w+)(ar|er|ir)$`.
    EsPronominal,
    /// Zero-regex matcher for Spanish accented verb + double enclitic (`dándomelo`).
    EsAccentedDoubleEnclitic,
    /// Zero-regex matcher for Spanish accented verb + single enclitic (`cómelo`).
    EsAccentedSingleEnclitic,
    /// Zero-regex matcher for Spanish short imperative + enclitic (`hazlo`, `dime`).
    EsShortImperativeEnclitic,
    /// Zero-regex matcher for German separated verb prefix (`macht ... auf`).
    DeSeparatedPrefix(&'static str),
    /// Zero-regex matcher for German `ge<stem><ending>` past participles.
    DeBasicPastParticiple {
        /// Inflected participle suffix (`"t"` or `"en"`).
        ending: &'static str,
    },
    /// Zero-regex matcher for German `<prefix>ge<stem><ending>` separable past participles.
    DeSeparablePastParticiple {
        /// Inflected participle suffix (`"t"` or `"en"`).
        ending: &'static str,
    },
    /// Fallback arbitrary regular expression matcher.
    Regex(Regex),
}

impl PartialEq for RuleMatcher {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Suffix(a), Self::Suffix(b))
            | (Self::Prefix(a), Self::Prefix(b))
            | (Self::WholeWord(a), Self::WholeWord(b)) => a == b,
            (
                Self::StemChange {
                    stem: s1,
                    endings: e1,
                    ascii_lower_only: a1,
                },
                Self::StemChange {
                    stem: s2,
                    endings: e2,
                    ascii_lower_only: a2,
                },
            ) => s1 == s2 && e1 == e2 && a1 == a2,
            (Self::EsPronominal, Self::EsPronominal)
            | (Self::EsAccentedDoubleEnclitic, Self::EsAccentedDoubleEnclitic)
            | (Self::EsAccentedSingleEnclitic, Self::EsAccentedSingleEnclitic)
            | (Self::EsShortImperativeEnclitic, Self::EsShortImperativeEnclitic) => true,
            (Self::DeSeparatedPrefix(a), Self::DeSeparatedPrefix(b)) => a == b,
            (Self::DeBasicPastParticiple { ending: a }, Self::DeBasicPastParticiple { ending: b }) => {
                a == b
            }
            (
                Self::DeSeparablePastParticiple { ending: a },
                Self::DeSeparablePastParticiple { ending: b },
            ) => a == b,
            (Self::Regex(a), Self::Regex(b)) => a.as_str() == b.as_str(),
            _ => false,
        }
    }
}

impl RuleMatcher {
    /// Returns `true` if `text` satisfies this matcher.
    #[inline]
    pub fn matches(&self, text: &str) -> bool {
        match self {
            Self::Suffix(lit) => text.ends_with(lit.as_str()),
            Self::Prefix(lit) => text.starts_with(lit.as_str()),
            Self::WholeWord(lit) => text == lit.as_str(),
            Self::StemChange {
                stem,
                endings,
                ascii_lower_only,
            } => match_stem_change(text, stem, endings, *ascii_lower_only),
            Self::EsPronominal => match_es_pronominal(text).is_some(),
            Self::EsAccentedDoubleEnclitic => match_es_accented_double_enclitic(text).is_some(),
            Self::EsAccentedSingleEnclitic => match_es_accented_single_enclitic(text).is_some(),
            Self::EsShortImperativeEnclitic => match_es_short_imperative_enclitic(text).is_some(),
            Self::DeSeparatedPrefix(prefix) => match_de_separated_prefix(text, prefix).is_some(),
            Self::DeBasicPastParticiple { ending } => {
                match_de_basic_past_participle(text, ending).is_some()
            }
            Self::DeSeparablePastParticiple { ending } => {
                match_de_separable_past_participle(text, ending).is_some()
            }
            Self::Regex(re) => re.is_match(text).unwrap_or(false),
        }
    }

    /// Returns the distinct trailing characters this matcher can match, if bounded and non-empty.
    fn suffix_last_chars(&self) -> Option<SmallVec<[char; 6]>> {
        let mut out: SmallVec<[char; 6]> = SmallVec::new();
        match self {
            Self::Suffix(s) if !s.is_empty() => {
                out.push(s.chars().next_back().unwrap());
                Some(out)
            }
            Self::StemChange { endings, .. } => {
                if endings.is_empty() || endings.iter().any(|e| e.is_empty()) {
                    return None;
                }
                for ending in endings {
                    let ch = ending.chars().next_back().unwrap();
                    if !out.contains(&ch) {
                        out.push(ch);
                    }
                }
                Some(out)
            }
            Self::EsPronominal => {
                out.push('r');
                Some(out)
            }
            Self::EsAccentedDoubleEnclitic => {
                out.extend(['o', 'a', 's']);
                Some(out)
            }
            Self::EsAccentedSingleEnclitic | Self::EsShortImperativeEnclitic => {
                out.extend(['e', 's', 'o', 'a']);
                Some(out)
            }
            Self::DeSeparatedPrefix(p) if !p.is_empty() => {
                out.push(p.chars().next_back().unwrap());
                Some(out)
            }
            Self::DeBasicPastParticiple { ending } | Self::DeSeparablePastParticiple { ending }
                if !ending.is_empty() =>
            {
                out.push(ending.chars().next_back().unwrap());
                Some(out)
            }
            _ => None,
        }
    }

    /// Returns the literal pattern string (or regex source without trailing `$` if regex).
    pub fn pattern_str(&self) -> &str {
        match self {
            Self::Suffix(lit) | Self::Prefix(lit) | Self::WholeWord(lit) => lit.as_str(),
            Self::StemChange { stem, .. } | Self::DeSeparatedPrefix(stem) => stem,
            Self::DeBasicPastParticiple { ending }
            | Self::DeSeparablePastParticiple { ending } => ending,
            Self::EsPronominal
            | Self::EsAccentedDoubleEnclitic
            | Self::EsAccentedSingleEnclitic
            | Self::EsShortImperativeEnclitic => "",
            Self::Regex(re) => {
                let s = re.as_str();
                s.strip_suffix('$').unwrap_or(s)
            }
        }
    }

    /// Returns the underlying compiled [`Regex`], if this is a [`RuleMatcher::Regex`].
    #[inline]
    pub fn as_regex(&self) -> Option<&Regex> {
        match self {
            Self::Regex(re) => Some(re),
            _ => None,
        }
    }
}

/// Fast per-transform rule dispatch index replacing giant combined alternation regexes.
///
/// Transforms whose rules all constrain their trailing character use [`TransformIndex::SuffixLastChar`]
/// and participate in [`LanguageTransformer`]'s top-level `suffix_transforms_by_last_char` index.
/// Transforms mixing suffix-constrained rules with prefix/whole-word/unconstrained rules use
/// [`TransformIndex::Mixed`] to skip non-matching rules in O(1) while preserving exact rule order.
#[derive(Debug, Clone)]
pub enum TransformIndex {
    /// Every rule constrains its trailing character, bucketed by that trailing character.
    SuffixLastChar(FastHashMap<char, SmallVec<[u16; 8]>>),
    /// Every rule is a non-empty literal prefix, bucketed by its leading character.
    PrefixFirstChar(FastHashMap<char, SmallVec<[u16; 8]>>),
    /// Every rule is a literal whole-word match, keyed by exact text.
    WholeWord(FastHashMap<CompactString, SmallVec<[u16; 4]>>),
    /// Heterogeneous transform: suffix, prefix, and whole-word rules are indexed alongside a
    /// smaller `always_check` tail, evaluated in ascending original rule order.
    Mixed {
        suffix_by_last_char: FastHashMap<char, SmallVec<[u16; 8]>>,
        prefix_by_first_char: FastHashMap<char, SmallVec<[u16; 8]>>,
        whole_word: FastHashMap<CompactString, SmallVec<[u16; 4]>>,
        always_check: Vec<u16>,
    },
    /// Empty or fully unconstrained rule list scanned linearly in rule order.
    ScanAll,
}

impl TransformIndex {
    fn build(rules: &[InternalRule]) -> Self {
        if rules.is_empty() {
            return Self::ScanAll;
        }
        if rules
            .iter()
            .all(|r| r.matcher.suffix_last_chars().is_some())
        {
            let mut map: FastHashMap<char, SmallVec<[u16; 8]>> = FastHashMap::new();
            for (idx, rule) in rules.iter().enumerate() {
                if let Some(chars) = rule.matcher.suffix_last_chars() {
                    for ch in chars {
                        map.entry(ch).or_default().push(idx as u16);
                    }
                }
            }
            return Self::SuffixLastChar(map);
        }
        if rules
            .iter()
            .all(|r| matches!(&r.matcher, RuleMatcher::Prefix(p) if !p.is_empty()))
        {
            let mut map: FastHashMap<char, SmallVec<[u16; 8]>> = FastHashMap::new();
            for (idx, rule) in rules.iter().enumerate() {
                if let RuleMatcher::Prefix(p) = &rule.matcher {
                    let ch = p.chars().next().unwrap();
                    map.entry(ch).or_default().push(idx as u16);
                }
            }
            return Self::PrefixFirstChar(map);
        }
        if rules
            .iter()
            .all(|r| matches!(&r.matcher, RuleMatcher::WholeWord(_)))
        {
            let mut map: FastHashMap<CompactString, SmallVec<[u16; 4]>> = FastHashMap::new();
            for (idx, rule) in rules.iter().enumerate() {
                if let RuleMatcher::WholeWord(w) = &rule.matcher {
                    map.entry(w.clone()).or_default().push(idx as u16);
                }
            }
            return Self::WholeWord(map);
        }

        let mut suffix_by_last_char: FastHashMap<char, SmallVec<[u16; 8]>> = FastHashMap::new();
        let mut prefix_by_first_char: FastHashMap<char, SmallVec<[u16; 8]>> = FastHashMap::new();
        let mut whole_word: FastHashMap<CompactString, SmallVec<[u16; 4]>> = FastHashMap::new();
        let mut always_check: Vec<u16> = Vec::new();

        for (idx, rule) in rules.iter().enumerate() {
            let r_idx = idx as u16;
            if let Some(chars) = rule.matcher.suffix_last_chars() {
                for ch in chars {
                    suffix_by_last_char.entry(ch).or_default().push(r_idx);
                }
            } else if let RuleMatcher::Prefix(p) = &rule.matcher {
                if let Some(ch) = p.chars().next() {
                    prefix_by_first_char.entry(ch).or_default().push(r_idx);
                } else {
                    always_check.push(r_idx);
                }
            } else if let RuleMatcher::WholeWord(w) = &rule.matcher {
                whole_word.entry(w.clone()).or_default().push(r_idx);
            } else {
                always_check.push(r_idx);
            }
        }

        if suffix_by_last_char.is_empty()
            && prefix_by_first_char.is_empty()
            && whole_word.is_empty()
        {
            return Self::ScanAll;
        }

        Self::Mixed {
            suffix_by_last_char,
            prefix_by_first_char,
            whole_word,
            always_check,
        }
    }
}

/// Compiled representation of a [`Transform`] with bitflag conditions and a fast rule index.
#[derive(Debug, Clone)]
pub struct InternalTransform {
    /// Transform identifier key from the [`TransformMap`].
    pub id: &'static str,
    /// Human-readable transform name.
    pub name: &'static str,
    /// Compiled rules belonging to this transform.
    pub rules: Vec<InternalRule>,
    /// Fast dispatch index over [`Self::rules`].
    pub index: TransformIndex,
    /// Optional human-readable description of the transform.
    pub description: Option<&'static str>,
}

/// Internal candidate chain of inflection rules produced during lookup.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct InternalInflectionRuleChainCandidate {
    /// Where the inflection information originated.
    pub source: InflectionSource,
    /// Sequence of internal transform IDs applied.
    pub inflection_rules: SmallVec<[CompactString; 4]>,
}

/// Compiled form of a [`Rule`] with resolved condition bitmasks.
#[derive(Debug, Clone)]
pub struct InternalRule {
    /// Whether this rule matches a suffix, prefix, whole word, or custom pattern.
    pub rule_type: RuleType,
    /// Matcher tested against candidate text to check applicability.
    pub matcher: RuleMatcher,
    /// Literal affix string for fast prefix/suffix/whole-word matching, if applicable.
    pub inflected_str: Option<CompactString>,
    /// Replacement string used by generic deinflection functions.
    pub deinflected: &'static str,
    /// Deinflection strategy executed when this rule matches.
    pub deinflect_fn: DeinflectFnType,
    /// Bitmask of required input conditions.
    pub conditions_in: usize,
    /// Bitmask of output conditions produced after applying the rule.
    pub conditions_out: usize,
}

impl RuleDeinflectFnTrait for InternalRule {
    fn rule_type(&self) -> RuleType {
        self.rule_type
    }
    fn deinflect_fn_type(&self) -> DeinflectFnType {
        self.deinflect_fn.clone()
    }
    fn inflected(&self) -> &str {
        self.matcher.pattern_str()
    }
    fn inflected_str(&self) -> Option<&str> {
        self.inflected_str.as_deref()
    }
    fn matcher(&self) -> &RuleMatcher {
        &self.matcher
    }
    fn deinflected(&self) -> &str {
        self.deinflected
    }
}

/// A candidate deinflected text string together with its active conditions and step trace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransformedText {
    /// Deinflected candidate text.
    pub text: CompactString,
    /// Bitmask of active condition flags for this candidate.
    pub conditions: usize,
    /// Sequence of transformation frames that produced this candidate.
    pub trace: Trace,
}

impl TransformedText {
    /// Constructs a [`TransformedText`] from `text`, `conditions`, and `trace`.
    pub fn create_transformed_text(
        text: impl Into<CompactString>,
        conditions: usize,
        trace: Trace,
    ) -> Self {
        Self {
            text: text.into(),
            conditions,
            trace,
        }
    }
}

/// Ordered sequence of [`TraceFrame`] steps recording how a word was deinflected.
pub type Trace = SmallVec<[TraceFrame; 4]>;

/// A single deinflection step recorded in a [`Trace`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TraceFrame {
    /// Text after applying the rule.
    pub text: CompactString,
    /// Identifier of the transform that applied.
    pub transform: Cow<'static, str>,
    /// Index of the rule within the transform.
    pub rule_index: usize,
}

/// Mapping from condition type names to bitflag masks.
pub type ConditionTypeToConditionFlagsMap = FastHashMap<String, u32>;

/// Compiled internal representation of a [`LanguageTransformDescriptor`].
pub struct LanguageTransformDescriptorInternal {
    transforms: Vec<InternalTransform>,
    condition_type_to_condition_flags_map: ConditionTypeToConditionFlagsMap,
    part_of_speech_to_condition_flags_map: ConditionTypeToConditionFlagsMap,
}

/// User-facing candidate chain of inflection rules and its origin.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Hash, PartialOrd, Ord)]
pub struct InflectionRuleChainCandidate {
    /// Origin of the inflection rules.
    pub source: InflectionSource,
    /// Ordered list of user-facing inflection rules.
    pub inflection_rules: InflectionRuleChain,
}
impl Eq for InflectionRuleChainCandidate {}

/// Origin of an inflection rule chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InflectionSource {
    /// Inferred algorithmically by the deinflector.
    Algorithm,
    /// Provided by a dictionary entry.
    Dictionary,
    /// Confirmed by both the algorithm and a dictionary entry.
    Both,
}

/// Ordered list of user-facing [`InflectionRule`] entries.
pub type InflectionRuleChain = Vec<InflectionRule>;

/// User-facing inflection rule name and optional description.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Eq, PartialOrd, Ord, Hash)]
pub struct InflectionRule {
    /// Display name of the inflection rule.
    pub name: String,
    /// Optional explanatory description.
    pub description: Option<String>,
}

/// Errors for [`LanguageTransformer`].
#[derive(snafu::Snafu, Debug)]
pub enum LanguageTransformerError {
    /// A transform rule referenced an invalid or unknown condition.
    #[snafu(display("invalid transform conditions: {transform_id}.rules[{index}]"))]
    InvalidConditions {
        /// Underlying condition resolution error.
        source: ConditionError,
        /// Identifier of the transform containing the invalid rule.
        transform_id: String,
        /// Zero-based index of the rule within the transform.
        index: usize,
    },
    /// Failed to construct the condition flags map.
    #[snafu(display("Failed to get conditions_flag_map: {e}"))]
    ConditionsFlagMap {
        /// Error description.
        e: String,
    },
    /// A cycle was detected while applying deinflection rules.
    #[snafu(display(
        "[cycle detected]\n  transform: [{transform_name}] rule[{j}]\n  text: {text}\n  trace: {trace:?}"
    ))]
    CycleDetected {
        /// Name of the transform where the cycle occurred.
        transform_name: String,
        /// Rule index within the transform.
        j: usize,
        /// Candidate text at the point of cycle detection.
        text: String,
        /// Trace accumulated prior to the cycle.
        trace: Vec<TraceFrame>,
    },
}

/// Errors that can occur when resolving condition definitions and bitflags.
#[derive(thiserror::Error)]
pub enum ConditionError {
    /// A referenced condition name was not found in the condition flags map.
    #[error("Map does not contain condition: ({condition:?})")]
    Missing {
        /// Index of the missing condition in the input slice.
        index: usize,
        /// Name of the missing condition.
        condition: String,
    },
    /// The provided condition types slice was empty.
    #[error("`condition_types` is empty.")]
    EmptyTypes,
    /// Sub-conditions formed a circular dependency.
    #[error("Cycle detected in sub-rule declarations. The conditions [{conditions}] form a dependency cycle. Sub-rules cannot reference each other in a loop.")]
    SubRuleCycle {
        /// Formatted cycle of condition names.
        conditions: String,
    },
    /// More than 32 distinct base conditions were registered.
    #[error("Maximum Number of Conditions was Exceeded.")]
    MaxConditions,
}

impl std::fmt::Debug for ConditionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "({self})")
    }
}

/// [`MultiLanguageTransformer`](crate::multi_language_transformer::MultiLanguageTransformer)'s inner language-specific deconjugator.
#[derive(Debug, Clone, Default)]
pub struct LanguageTransformer {
    next_flag_index: usize,
    transforms: Vec<InternalTransform>,
    transform_id_to_index: FastHashMap<&'static str, usize>,
    suffix_transforms_by_last_char: FastHashMap<char, Vec<u16>>,
    other_transforms: Vec<u16>,
    condition_type_to_condition_flags_map: FastIndexMap<String, usize>,
    part_of_speech_to_condition_flags_map: FastIndexMap<String, usize>,
}

impl LanguageTransformer {
    /// Creates an empty [`LanguageTransformer`] with no descriptors loaded.
    pub fn new() -> Self {
        Self::default()
    }

    fn clear(&mut self) {
        self.next_flag_index = 0;
        self.transforms.clear();
        self.transform_id_to_index.clear();
        self.suffix_transforms_by_last_char.clear();
        self.other_transforms.clear();
        self.condition_type_to_condition_flags_map.clear();
        self.part_of_speech_to_condition_flags_map.clear();
    }

    fn rebuild_indices(&mut self) {
        self.transform_id_to_index.clear();
        self.suffix_transforms_by_last_char.clear();
        self.other_transforms.clear();

        for (t_idx, transform) in self.transforms.iter().enumerate() {
            self.transform_id_to_index.insert(transform.id, t_idx);
            let tid = t_idx as u16;
            match &transform.index {
                TransformIndex::SuffixLastChar(map) => {
                    for &ch in map.keys() {
                        self.suffix_transforms_by_last_char
                            .entry(ch)
                            .or_default()
                            .push(tid);
                    }
                }
                _ => self.other_transforms.push(tid),
            }
        }
    }

    /// Add a language transform descriptor to the transformer.
    pub fn add_descriptor(
        &mut self,
        descriptor: &LanguageTransformDescriptor,
    ) -> Result<(), LanguageTransformerError> {
        let transforms: &TransformMapInner = descriptor.transforms;
        let condition_entries = LanguageTransformDescriptor::_get_condition_entries(descriptor);
        let condition_flags_map = match self
            .get_condition_flags_map(condition_entries.clone(), self.next_flag_index)
        {
            Ok(cfm) => cfm,
            Err(e) => return Err(LanguageTransformerError::ConditionsFlagMap { e: e.to_string() }),
        };

        let mut transforms2: Vec<InternalTransform> = Vec::with_capacity(transforms.len());

        for entry in transforms.iter() {
            let (transform_id, transform) = entry;
            let Transform {
                name,
                description,
                rules,
                ..
            } = transform;
            let mut rules2: Vec<InternalRule> = Vec::with_capacity(rules.len());
            for (j, rule) in rules.iter().enumerate() {
                let Rule {
                    deinflect_fn,
                    rule_type,
                    matcher,
                    deinflected,
                    conditions_in,
                    conditions_out,
                    inflected_str,
                } = rule.clone();

                let condition_flags_in = LanguageTransformer::get_condition_flags_strict(
                    &condition_flags_map.map,
                    conditions_in,
                )
                .context(InvalidConditionsSnafu {
                    index: j,
                    transform_id: transform_id.to_string(),
                })?;

                let condition_flags_out = LanguageTransformer::get_condition_flags_strict(
                    &condition_flags_map.map,
                    conditions_out,
                )
                .context(InvalidConditionsSnafu {
                    index: j,
                    transform_id: transform_id.to_string(),
                })?;

                rules2.push(InternalRule {
                    deinflect_fn,
                    rule_type,
                    matcher,
                    inflected_str,
                    deinflected: deinflected.unwrap_or(""),
                    conditions_in: condition_flags_in,
                    conditions_out: condition_flags_out,
                });
            }

            let index = TransformIndex::build(&rules2);
            transforms2.push(InternalTransform {
                id: transform_id,
                name,
                description: *description,
                rules: rules2,
                index,
            });
        }
        self.next_flag_index = condition_flags_map.next_flag_index;
        self.transforms.extend(transforms2);
        self.rebuild_indices();
        for ConditionMapEntry(condition_type, condition) in &condition_entries {
            if let Some(flags) = condition_flags_map.map.get(condition_type.as_str()) {
                self.condition_type_to_condition_flags_map
                    .insert(condition_type.to_string(), *flags);
                if condition.is_dictionary_form {
                    self.part_of_speech_to_condition_flags_map
                        .insert(condition_type.to_string(), *flags);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn get_condition_flags_from_parts_of_speech(
        &self,
        parts_of_speech: &[impl AsRef<str>],
    ) -> usize {
        self.get_condition_flags(&self.part_of_speech_to_condition_flags_map, parts_of_speech)
    }

    pub(crate) fn get_condition_flags_from_condition_types(
        &self,
        condition_types: &[impl AsRef<str>],
    ) -> usize {
        self.get_condition_flags(&self.condition_type_to_condition_flags_map, condition_types)
    }

    pub(crate) fn get_condition_flags_from_single_condition_type<T: AsRef<str>>(
        &self,
        condition_type: T,
    ) -> usize {
        self.get_condition_flags(
            &self.condition_type_to_condition_flags_map,
            &[condition_type.as_ref()],
        )
    }

    fn apply_transform(
        &self,
        transform_idx: usize,
        text: &str,
        conditions: usize,
        parent_idx: usize,
        results: &mut Vec<TransformedText>,
    ) {
        let transform = &self.transforms[transform_idx];
        let transform_id = transform.id;
        let mut try_rule = |j: usize| {
            let rule = &transform.rules[j];
            if !Self::conditions_match(conditions, rule.conditions_in) || !rule.matches_text(text) {
                return;
            }

            // Cycle detection
            if results[parent_idx].trace.iter().any(|frame| {
                frame.transform == transform_id && frame.rule_index == j && frame.text == text
            }) {
                let e = LanguageTransformerError::CycleDetected {
                    transform_name: transform.name.into(),
                    j,
                    text: text.to_string(),
                    trace: results[parent_idx].trace.to_vec(),
                };
                eprintln!("[error]: {e}");
                return;
            }

            let new_text = rule.deinflect(text);
            let new_frame = TraceFrame {
                transform: Cow::Borrowed(transform_id),
                rule_index: j,
                text: CompactString::from(text),
            };
            let parent_trace = &results[parent_idx].trace;
            let mut new_trace = Trace::with_capacity(parent_trace.len() + 1);
            new_trace.push(new_frame);
            new_trace.extend(parent_trace.iter().cloned());
            results.push(TransformedText::create_transformed_text(
                new_text,
                rule.conditions_out,
                new_trace,
            ));
        };

        match &transform.index {
            TransformIndex::SuffixLastChar(map) => {
                if let Some(last_ch) = text.chars().next_back() {
                    if let Some(indices) = map.get(&last_ch) {
                        for &j in indices {
                            try_rule(j as usize);
                        }
                    }
                }
            }
            TransformIndex::PrefixFirstChar(map) => {
                if let Some(first_ch) = text.chars().next() {
                    if let Some(indices) = map.get(&first_ch) {
                        for &j in indices {
                            try_rule(j as usize);
                        }
                    }
                }
            }
            TransformIndex::WholeWord(map) => {
                if let Some(indices) = map.get(text) {
                    for &j in indices {
                        try_rule(j as usize);
                    }
                }
            }
            TransformIndex::Mixed {
                suffix_by_last_char,
                prefix_by_first_char,
                whole_word,
                always_check,
            } => {
                let mut candidates: SmallVec<[u16; 32]> = SmallVec::new();
                if !suffix_by_last_char.is_empty() {
                    if let Some(last_ch) = text.chars().next_back() {
                        if let Some(indices) = suffix_by_last_char.get(&last_ch) {
                            candidates.extend_from_slice(indices);
                        }
                    }
                }
                if !prefix_by_first_char.is_empty() {
                    if let Some(first_ch) = text.chars().next() {
                        if let Some(indices) = prefix_by_first_char.get(&first_ch) {
                            candidates.extend_from_slice(indices);
                        }
                    }
                }
                if !whole_word.is_empty() {
                    if let Some(indices) = whole_word.get(text) {
                        candidates.extend_from_slice(indices);
                    }
                }
                if !always_check.is_empty() {
                    candidates.extend_from_slice(always_check);
                }
                candidates.sort_unstable();
                candidates.dedup();
                for j in candidates {
                    try_rule(j as usize);
                }
            }
            TransformIndex::ScanAll => {
                for j in 0..transform.rules.len() {
                    try_rule(j);
                }
            }
        }
    }

    // Excerpt from: impl LanguageTransformer
    /// https://github.com/yomidevs/yomitan/blob/c3bec65bc44a33b1b1686e5d81a6910e42889174/ext/js/language/language-transformer.js#L120C11-L120C11
    pub(crate) fn transform(&self, source_text: impl AsRef<str>) -> Vec<TransformedText> {
        let source_text = source_text.as_ref();
        let mut results = vec![TransformedText::create_transformed_text(
            source_text,
            0,
            Trace::new(),
        )];

        let mut i = 0;
        while i < results.len() {
            let text = results[i].text.clone();
            let conditions = results[i].conditions;

            let suffix_list = text
                .chars()
                .next_back()
                .and_then(|c| self.suffix_transforms_by_last_char.get(&c))
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let other_list = self.other_transforms.as_slice();

            let (mut si, mut oi) = (0usize, 0usize);
            while si < suffix_list.len() && oi < other_list.len() {
                let s_idx = suffix_list[si];
                let o_idx = other_list[oi];
                if s_idx < o_idx {
                    self.apply_transform(s_idx as usize, &text, conditions, i, &mut results);
                    si += 1;
                } else {
                    self.apply_transform(o_idx as usize, &text, conditions, i, &mut results);
                    oi += 1;
                }
            }
            while si < suffix_list.len() {
                self.apply_transform(suffix_list[si] as usize, &text, conditions, i, &mut results);
                si += 1;
            }
            while oi < other_list.len() {
                self.apply_transform(other_list[oi] as usize, &text, conditions, i, &mut results);
                oi += 1;
            }

            i += 1;
        }

        results
    }

    pub(crate) fn extend_trace(&self, trace: Trace, new_frame: TraceFrame) -> Trace {
        let mut new_trace = Trace::with_capacity(trace.len() + 1);
        new_trace.push(new_frame);
        new_trace.extend(trace);
        new_trace
    }

    /// Resolves internal `inflection_rules` IDs into user-facing [`InflectionRuleChain`] items.
    pub fn get_user_facing_inflection_rules(
        &self,
        inflection_rules: &[impl AsRef<str>],
    ) -> InflectionRuleChain {
        inflection_rules
            .iter()
            .map(|rule| {
                let rule_id = rule.as_ref();
                if let Some(&idx) = self.transform_id_to_index.get(rule_id) {
                    let full_rule = &self.transforms[idx];
                    return InflectionRule {
                        name: full_rule.name.to_string(),
                        description: full_rule.description.map(str::to_string),
                    };
                }
                InflectionRule {
                    name: rule_id.to_string(),
                    description: None,
                }
            })
            .collect()
    }

    /// If `currentConditions` is `0`, then `nextConditions` is ignored and `true` is returned.
    /// Otherwise, there must be at least one shared condition between `currentConditions` and `nextConditions`.
    pub fn conditions_match(current_conditions: usize, next_conditions: usize) -> bool {
        current_conditions == 0 || (current_conditions & next_conditions) != 0
    }

    /// Builds a [`ConditionFlagsMap`] from `conditions`, assigning unique bitflags and resolving sub-conditions.
    pub fn get_condition_flags_map(
        &self,
        conditions: Vec<ConditionMapEntry>,
        next_flag_index: usize,
    ) -> Result<ConditionFlagsMap, ConditionError> {
        const MAX_FLAG_LIMIT: usize = 32;
        let mut next_flag_index = next_flag_index;
        let mut condition_flags_map = FastIndexMap::with_capacity_and_hasher(
            conditions.len(),
            rapidhash::fast::RandomState::default(),
        );
        let mut targets = conditions;
        while !targets.is_empty() {
            let mut next_targets = Vec::with_capacity(targets.len());
            let targets_len = targets.len();
            for target in targets {
                let ConditionMapEntry(condition_type, condition) = target.clone();
                let sub_conditions = condition.sub_conditions;
                let flags;
                match sub_conditions {
                    Some(sub_conditions) => {
                        let Ok(multi_flags) = LanguageTransformer::get_condition_flags_strict(
                            &condition_flags_map,
                            sub_conditions,
                        ) else {
                            next_targets.push(target);
                            continue;
                        };
                        flags = multi_flags
                    }
                    None => {
                        if next_flag_index >= MAX_FLAG_LIMIT {
                            return Err(ConditionError::MaxConditions);
                        }
                        flags = 1 << next_flag_index;
                        next_flag_index += 1;
                    }
                }
                condition_flags_map.insert(condition_type, flags);
            }
            if next_targets.len() == targets_len {
                let cycle_conditions: Vec<String> = next_targets
                    .iter()
                    .map(|entry| format!("{:?}", entry.0))
                    .collect();
                return Err(ConditionError::SubRuleCycle {
                    conditions: cycle_conditions.join(" -> "),
                });
            }
            targets = std::mem::take(&mut next_targets);
        }
        Ok(ConditionFlagsMap {
            map: condition_flags_map,
            next_flag_index,
        })
    }

    /// Converts a Rule's condition flags into a single condition
    /// &\[&str\] -> usize (for InternalRule's conditions)
    pub fn get_condition_flags_strict<'a>(
        condition_flags_map: &FastIndexMap<String, usize>,
        condition_types: &'a [&'a str],
    ) -> Result<usize, ConditionError> {
        let mut flags = 0;

        for (index, cond_type) in condition_types.iter().enumerate() {
            let Some(flags2) = condition_flags_map.get(*cond_type) else {
                return Err(ConditionError::Missing {
                    index,
                    condition: cond_type.to_string(),
                });
            };
            flags |= flags2;
        }

        Ok(flags)
    }

    fn get_condition_flags(
        &self,
        condition_flags_map: &FastIndexMap<String, usize>,
        condition_types: &[impl AsRef<str>],
    ) -> usize {
        let mut flags = 0;
        for condition_type in condition_types {
            let flags2 = condition_flags_map
                .get(condition_type.as_ref())
                .copied()
                .unwrap_or(0);
            flags |= flags2;
        }
        flags
    }
}

/// Named [ConditionMapObject](https://github.com/yomidevs/yomitan/blob/37d13a8a1abc15f4e91cef5bfdc1623096855bb0/types/ext/language-transformer.d.ts#L24) in yomitan.
#[derive(Debug, Clone)]
pub struct ConditionMap(pub IndexMap<&'static str, Condition>);

impl std::ops::Deref for ConditionMap {
    type Target = IndexMap<&'static str, Condition>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Single key-value entry in a [`ConditionMap`].
#[derive(Debug, Clone)]
pub struct ConditionMapEntry(String, Condition);

/// Static descriptor defining all conditions and transforms for a single language.
#[derive(Debug, Clone)]
pub struct LanguageTransformDescriptor {
    /// ISO language code (e.g. `"ja"`, `"en"`, `"es"`, `"de"`).
    pub language: &'static str,
    /// Map of condition identifiers to [`Condition`] definitions.
    pub conditions: &'static ConditionMap,
    /// Map of transform identifiers to [`Transform`] definitions.
    pub transforms: &'static TransformMap,
}

impl LanguageTransformDescriptor {
    /// Returns all condition entries as owned [`ConditionMapEntry`] values.
    pub fn _get_condition_entries(&self) -> Vec<ConditionMapEntry> {
        self.conditions
            .iter()
            .map(|(str, cond)| ConditionMapEntry(str.to_string(), cond.to_owned()))
            .collect()
    }
}

/// Resolved mapping from condition names to bitmasks alongside the next free bit index.
#[derive(Debug, Clone, PartialEq)]
pub struct ConditionFlagsMap {
    /// Mapping from condition identifier to bitmask.
    pub map: FastIndexMap<String, usize>,
    /// Next unused bit index.
    pub next_flag_index: usize,
}

/// Definition of a grammatical or part-of-speech condition used to constrain rule chaining.
#[derive(Debug, Clone)]
//#[serde(rename_all = "camelCase")]
pub struct Condition {
    /// Human-readable condition name.
    pub name: &'static str,
    /// Whether this condition corresponds to a dictionary-form part of speech.
    pub is_dictionary_form: bool,
    /// Optional localized names for this condition.
    pub i18n: Option<Vec<RuleI18n>>,
    /// Optional list of sub-condition keys whose bitflags are combined for this condition.
    pub sub_conditions: Option<&'static [&'static str]>,
}

#[derive(thiserror::Error, Clone, Debug, Deserialize)]
enum DeserializeTransformMapError {
    #[error("failed to deserialize transform map")]
    Failed,
}

type TransformMapInner = IndexMap<&'static str, Transform>;
/// Ordered map of transform identifiers to [`Transform`] definitions (`TransformMapObject` in Yomitan).
#[derive(Debug, Clone)]
pub struct TransformMap(pub TransformMapInner);

// impl<'de> Deserialize<'de> for TransformMap {
//     fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
//     where
//         D: Deserializer<'de>,
//     {
//         // Use the IndexMap's deserialization
//         let inner = TransformMapInner::deserialize(deserializer)?;
//         Ok(TransformMap(inner))
//     }
// }

impl std::ops::Deref for TransformMap {
    type Target = TransformMapInner;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// A named group of deinflection [`Rule`]s representing a grammatical transformation.
#[derive(Debug, Clone)]
pub struct Transform {
    /// Human-readable transform name.
    pub name: &'static str,
    /// Optional description or example of the transformation.
    pub description: Option<&'static str>,
    /// Optional localized transform names and descriptions.
    pub i18n: Option<Vec<TransformI18n>>,
    /// Rules belonging to this transform.
    pub rules: Vec<Rule>,
}

/// Localized name and description for a [`Transform`].
#[derive(Debug, Clone)]
pub struct TransformI18n {
    /// ISO language code of the localization.
    pub language: &'static str,
    /// Localized transform name.
    pub name: &'static str,
    /// Optional localized description.
    pub description: Option<&'static str>,
}

impl Display for DeinflectFnType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
/// Holds every deinflect variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeinflectFnType {
    /// Replace a trailing suffix using `inflected` / `deinflected`.
    GenericSuffix,
    /// Replace a leading prefix using `inflected` / `deinflected`.
    GenericPrefix,
    /// Replace an exact whole-word match using `inflected` / `deinflected`.
    GenericWholeWord,
    /// English phrasal verb inflection builder.
    EnCreatePhrasalVerbInflection,
    /// English phrasal verb with an interposed object.
    EnPhrasalVerbInterposedObjectRule,
    /// Stem-changing rule parameterized by stem replacement and literal ending list.
    GenericStemChange {
        /// Inflected stem substring to replace.
        stem_from: &'static str,
        /// Dictionary-form stem replacement.
        stem_to: &'static str,
        /// Literal inflected endings matching the suffix of the word.
        endings: SmallVec<[&'static str; 6]>,
        /// Dictionary-form ending replacement.
        ending_to: &'static str,
    },
    /// Stem-changing rule with a special-cased prefix/stem override (e.g. Spanish *jugar*, *oler*).
    SpecialCasedStemChange {
        /// Prefix triggering the special stem replacement.
        prefix: &'static str,
        /// Special-case inflected stem.
        special_stem_from: &'static str,
        /// Special-case dictionary stem.
        special_stem_to: &'static str,
        /// Default inflected stem.
        default_stem_from: &'static str,
        /// Default dictionary stem.
        default_stem_to: &'static str,
        /// Literal inflected endings matching the suffix of the word.
        endings: SmallVec<[&'static str; 6]>,
        /// Dictionary-form ending replacement.
        ending_to: &'static str,
    },
    /// Spanish pronominal verb rule.
    Pronominal,
    /// Spanish enclitic pronoun and accent stripping rule.
    EsStripEncliticAndAccent,
    /// German separated verb prefix rule.
    DeSeparatedPrefix,
    /// German basic past participle (`ge-`) rule.
    DeBasicPastParticiple,
    /// German separable verb past participle (`-ge-`) rule.
    DeSeparablePastParticiple,
}

/// Trait for Rule's to deinflect text
/// Provides `deinflect(&self, &str)` trait method
/// Used in [`LanguageTransformer`]'s `.transform()` method
pub trait RuleDeinflectFnTrait: 'static {
    /// Returns the rule's [`RuleType`].
    fn rule_type(&self) -> RuleType;
    /// Returns the rule's [`DeinflectFnType`] deinflection strategy.
    fn deinflect_fn_type(&self) -> DeinflectFnType;
    /// Returns the inflected pattern string without a trailing `$` anchor.
    fn inflected(&self) -> &str;
    /// Returns the literal affix string, if available.
    fn inflected_str(&self) -> Option<&str>;
    /// Returns the compiled [`RuleMatcher`].
    fn matcher(&self) -> &RuleMatcher;
    /// Returns the replacement string used by generic rules.
    fn deinflected(&self) -> &str;

    /// Fast literal match for Suffix, Prefix, and WholeWord rules,
    /// falling back to regex only for `RuleMatcher::Regex`.
    #[inline]
    fn matches_text(&self, text: &str) -> bool {
        self.matcher().matches(text)
    }

    /// Matches on [`DeinflectFnType`]
    fn deinflect(&self, text: &str) -> String {
        match self.deinflect_fn_type() {
            DeinflectFnType::GenericSuffix => self.deinflect_generic_suffix(text),
            DeinflectFnType::GenericPrefix => self.deinflect_generic_prefix(text),
            DeinflectFnType::GenericWholeWord => self.deinflected().to_string(),
            DeinflectFnType::EnCreatePhrasalVerbInflection => {
                self.english_create_phrasal_verb_inflection_deinflect(text)
            }
            DeinflectFnType::EnPhrasalVerbInterposedObjectRule => {
                Self::english_create_phrasal_verb_interposed_object_rule(text)
            }
            DeinflectFnType::Pronominal => {
                if let Some(verb_with_ending) = match_es_pronominal(text) {
                    let mut out = String::with_capacity(verb_with_ending.len() + 2);
                    out.push_str(verb_with_ending);
                    out.push_str("se");
                    out
                } else {
                    text.to_string()
                }
            }
            DeinflectFnType::EsStripEncliticAndAccent => {
                let stem = match self.matcher() {
                    RuleMatcher::EsAccentedDoubleEnclitic => {
                        match_es_accented_double_enclitic(text)
                    }
                    RuleMatcher::EsAccentedSingleEnclitic => {
                        match_es_accented_single_enclitic(text)
                    }
                    RuleMatcher::EsShortImperativeEnclitic => {
                        match_es_short_imperative_enclitic(text)
                    }
                    _ => None,
                };
                if let Some(stem) = stem {
                    let mut out = String::with_capacity(stem.len());
                    for c in stem.chars() {
                        out.push(match c {
                            'á' => 'a',
                            'é' => 'e',
                            'í' => 'i',
                            'ó' => 'o',
                            'ú' => 'u',
                            other => other,
                        });
                    }
                    out
                } else {
                    text.to_string()
                }
            }
            DeinflectFnType::DeSeparatedPrefix => {
                if let RuleMatcher::DeSeparatedPrefix(prefix) = self.matcher() {
                    if let Some(verb) = match_de_separated_prefix(text, prefix) {
                        return format!("{verb} {}", self.deinflected());
                    }
                }
                text.to_string()
            }
            DeinflectFnType::DeBasicPastParticiple => {
                if let RuleMatcher::DeBasicPastParticiple { ending } = self.matcher() {
                    if let Some(stem) = match_de_basic_past_participle(text, ending) {
                        return format!("{stem}{}", self.deinflected());
                    }
                }
                text.to_string()
            }
            DeinflectFnType::DeSeparablePastParticiple => {
                if let RuleMatcher::DeSeparablePastParticiple { ending } = self.matcher() {
                    if let Some((prefix, stem)) = match_de_separable_past_participle(text, ending)
                    {
                        return format!("{prefix}{stem}{}", self.deinflected());
                    }
                }
                text.to_string()
            }
            DeinflectFnType::GenericStemChange {
                stem_from,
                stem_to,
                endings,
                ending_to,
            } => self.deinflect_generic_stem_change(text, stem_from, stem_to, &endings, ending_to),
            DeinflectFnType::SpecialCasedStemChange {
                prefix,
                special_stem_from,
                special_stem_to,
                default_stem_from,
                default_stem_to,
                endings,
                ending_to,
            } => self.deinflect_special_cased_stem_change(
                text,
                prefix,
                special_stem_from,
                special_stem_to,
                default_stem_from,
                default_stem_to,
                &endings,
                ending_to,
            ),
        }
    }

    /// Replace the first matching ending in `endings` on `text` with `ending_to`.
    #[inline]
    fn replace_matching_ending(text: String, endings: &[&'static str], ending_to: &str) -> String {
        for &ending in endings {
            if let Some(stem) = text.strip_suffix(ending) {
                if ending_to.is_empty() && stem.len() == text.len() {
                    return text;
                }
                let mut out = String::with_capacity(stem.len() + ending_to.len());
                out.push_str(stem);
                out.push_str(ending_to);
                return out;
            }
        }
        text
    }

    /// Deinflects a verb with a standard stem change (e.g., e->ie, o->ue).
    fn deinflect_generic_stem_change(
        &self,
        text: &str,
        stem_from: &'static str,
        stem_to: &'static str,
        endings: &[&'static str],
        ending_to: &'static str,
    ) -> String {
        let after_stem_replace = text.replacen(stem_from, stem_to, 1);
        Self::replace_matching_ending(after_stem_replace, endings, ending_to)
    }

    /// Deinflects a stem-changing verb that has a special case,
    /// like "jugar" (u->ue) or "oler" (o->hue).
    #[allow(clippy::too_many_arguments)]
    fn deinflect_special_cased_stem_change(
        &self,
        text: &str,
        special_case_prefix: &'static str,
        special_stem_from: &'static str,
        special_stem_to: &'static str,
        default_stem_from: &'static str,
        default_stem_to: &'static str,
        endings: &[&'static str],
        ending_to: &'static str,
    ) -> String {
        let (stem_from, stem_to) = if text.starts_with(special_case_prefix) {
            (special_stem_from, special_stem_to)
        } else {
            (default_stem_from, default_stem_to)
        };
        let after_stem_replace = text.replacen(stem_from, stem_to, 1);
        Self::replace_matching_ending(after_stem_replace, endings, ending_to)
    }

    /// Replaces a matching trailing suffix on `text` with `self.deinflected()`.
    fn deinflect_generic_suffix(&self, text: &str) -> String {
        let deinflected_suffix = self.deinflected();
        if let RuleMatcher::Suffix(lit) = self.matcher() {
            if let Some(stem) = text.strip_suffix(lit.as_str()) {
                return format!("{stem}{deinflected_suffix}");
            }
        }
        if let Some(inflected_literal_suffix) = self.inflected_str() {
            if let Some(stem) = text.strip_suffix(inflected_literal_suffix) {
                return format!("{stem}{deinflected_suffix}");
            }
        }
        if let Some(regex) = self.matcher().as_regex() {
            return regex.replace(text, deinflected_suffix).to_string();
        }
        text.to_string()
    }

    /// Replaces a matching leading prefix on `text` with `self.deinflected()`.
    fn deinflect_generic_prefix(&self, text: &str) -> String {
        let deinflected_prefix = self.deinflected();
        let inflected_literal_prefix = match self.matcher() {
            RuleMatcher::Prefix(lit) => lit.as_str(),
            _ => self
                .inflected_str()
                .expect("Prefix rule missing literal prefix"),
        };
        if let Some(slice) = text.strip_prefix(inflected_literal_prefix) {
            format!("{deinflected_prefix}{slice}")
        } else {
            text.to_string()
        }
    }

    /// [`DeinflectFnType::EnCreatePhrasalVerbInflection`]
    fn english_create_phrasal_verb_inflection_deinflect(&self, text: &str) -> String {
        let inflected = self.inflected_str().unwrap();
        let deinflected = self.deinflected();
        if let Some((verb, rest)) = text.split_once(' ') {
            if let Some(stem) = verb.strip_suffix(inflected) {
                return format!("{stem}{deinflected} {rest}");
            }
        }
        let pattern = format!(
            r"(?<=){}(?= (?:{}))",
            fancy_regex::escape(inflected),
            &*PHRASAL_VERB_WORD_DISJUNCTION
        );
        let re = Regex::new(&pattern).unwrap();
        re.replace(text, deinflected).to_string()
    }

    /// [`DeinflectFnType::EnPhrasalVerbInterposedObjectRule`]
    fn english_create_phrasal_verb_interposed_object_rule(term: &str) -> String {
        static INTERPOSED_OBJECT_RE: LazyLock<Regex> = LazyLock::new(|| {
            let pattern = format!(
                r"(?<=\w) (?:(?!\b({})\b).)+ (?=(?:{}))",
                &*PHRASAL_VERB_WORD_DISJUNCTION, &*PARTICLES_DISJUNCTION
            );
            Regex::new(&pattern).unwrap()
        });
        INTERPOSED_OBJECT_RE.replace(term, " ").to_string()
    }
}

fn regex_default() -> Regex {
    Regex::new(r"\d").unwrap()
}

/// Legacy type alias for [`Rule`].
pub type SuffixRule = Rule;

// #[derive(Debug, Clone)]
// pub struct SuffixRule {
//     //#[serde(rename = "type")]
//     pub rule_type: RuleType,
//     // Use custom deserialization function for `Regex`
//     //#[serde(deserialize_with = "deserialize_regex")]
//     pub is_inflected: fancy_regex::Regex,
//     pub inflected_str: Option<String>,
//     pub deinflected: &'static str,
//     pub deinflect_fn: DeinflectFnType,
//     pub conditions_in: &'static [&'static str],
//     pub conditions_out: &'static [&'static str],
// }
//
// impl RuleDeinflectFnTrait for SuffixRule {
//     fn deinflect_fn_type(&self) -> DeinflectFnType {
//         self.deinflect_fn
//     }
//     fn is_inflected_regex(&self) -> &Regex {
//         &self.is_inflected
//     }
//     fn inflected(&self) -> &str {
//         let str = self.is_inflected.as_str();
//         let res = (match str.ends_with('$') {
//             true => &str[..str.len() - 1],
//             false => str,
//         }) as _;
//         //dbug!(("getting inflected() from trait: {res}"));
//         res
//     }
//     fn inflected_str(&self) -> Option<&str> {
//         self.inflected_str.as_deref()
//     }
//     fn deinflected(&self) -> &'static str {
//         self.deinflected
//     }
// }
//
// impl PartialEq for SuffixRule {
//     fn eq(&self, other: &Self) -> bool {
//         self.rule_type == other.rule_type
//             && self.is_inflected.as_str() == other.is_inflected.as_str()
//             && self.deinflected == other.deinflected
//             && self.deinflect_fn == other.deinflect_fn
//             && self.conditions_in == other.conditions_in
//             && self.conditions_out == other.conditions_out
//     }
// }

/// Custom deserialization function for javascript Regex.
///
/// Note: If `RegExp.prototype.toJSON()` isn't used to serialize the regex,
/// it will default to an object: `{}`.
///> {"rgx":"/qux$/gi","date":"2014-03-21T23:11:33.749Z"}"
fn deserialize_regex<'de, D>(deserializer: D) -> Result<Regex, D::Error>
where
    D: Deserializer<'de>,
{
    let s: serde_json::Value = Deserialize::deserialize(deserializer)?;
    if let serde_json::Value::Object(obj) = s {
        if let Some(re_val) = obj.get("rgx") {
            if let serde_json::Value::String(re_str) = re_val {
                return Regex::new(re_str).map_err(serde::de::Error::custom);
            }
            unreachable!();
        }
        let def = Regex::new(r"").unwrap();
        return Ok(def);
    }
    panic!("'isInflected': was expected to be a regex object, found {s:?}");
}

#[cfg(test)]
mod suffix_rule {
    use std::sync::Arc;

    use super::{RuleType, SuffixRule};
    use fancy_regex::Regex;
}

/// Shared boxed deinflection closure type.
pub type DeinflectFn = Arc<dyn Fn(&str) -> String>;

/// A single deinflection rule belonging to a [`Transform`].
#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    /// How this rule matches text (suffix, prefix, whole word, or custom).
    pub rule_type: RuleType,
    /// Matcher evaluated against candidate text.
    pub matcher: RuleMatcher,
    /// Literal affix string without regex anchors/metacharacters, if available.
    pub inflected_str: Option<CompactString>,
    /// Target replacement string for generic suffix/prefix/whole-word rules.
    pub deinflected: Option<&'static str>,
    /// Deinflection strategy to apply when the rule matches.
    pub deinflect_fn: DeinflectFnType,
    /// Condition names required on the input text.
    pub conditions_in: &'static [&'static str],
    /// Condition names produced on the deinflected output text.
    pub conditions_out: &'static [&'static str],
}

impl RuleDeinflectFnTrait for Rule {
    fn rule_type(&self) -> RuleType {
        self.rule_type
    }
    fn deinflect_fn_type(&self) -> DeinflectFnType {
        self.deinflect_fn.clone()
    }
    fn matcher(&self) -> &RuleMatcher {
        &self.matcher
    }
    fn inflected(&self) -> &str {
        self.matcher.pattern_str()
    }
    fn inflected_str(&self) -> Option<&str> {
        self.inflected_str.as_deref()
    }
    fn deinflected(&self) -> &'static str {
        self.deinflected.unwrap_or("")
    }
}

// impl From<SuffixRule> for Rule {
//     fn from(suffix: SuffixRule) -> Self {
//         Self {
//             rule_type: suffix.rule_type,
//             is_inflected: suffix.is_inflected,
//             inflected_str: suffix.inflected_str,
//             deinflected: Some(suffix.deinflected),
//             deinflect_fn: suffix.deinflect_fn,
//             conditions_in: suffix.conditions_in,
//             conditions_out: suffix.conditions_out,
//         }
//     }
// }
//
// impl From<Rule> for SuffixRule {
//     fn from(x: Rule) -> Self {
//         Self {
//             rule_type: x.rule_type,
//             is_inflected: x.is_inflected,
//             inflected_str: x.inflected_str,
//             deinflected: x.deinflected.unwrap_or(""),
//             deinflect_fn: x.deinflect_fn,
//             conditions_in: x.conditions_in,
//             conditions_out: x.conditions_out,
//         }
//     }
// }

/// Localized display name for a [`Condition`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct RuleI18n {
    /// ISO language code of the localization.
    pub language: &'static str,
    /// Localized condition name.
    pub name: &'static str,
}

/// Classification of how a [`Rule`] matches candidate text.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
pub enum RuleType {
    /// Matches at the end of a word.
    Suffix,
    /// Matches at the start of a word.
    Prefix,
    /// Matches the entire word.
    WholeWord,
    /// Uses a custom regex/deinflection strategy.
    Other,
}

#[cfg(test)]
mod language_transformer_tests {

    use crate::ja::ja_transforms::JAPANESE_TRANSFORMS_DESCRIPTOR;

    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn add_descriptor() {
        let mut lt = LanguageTransformer::new();
        lt.add_descriptor(&JAPANESE_TRANSFORMS_DESCRIPTOR).unwrap();
        #[rustfmt::skip]
        let assert_postcfm: FastIndexMap<String, usize> = FastIndexMap::from_iter([("v1".into(), 3), ("v5".into(), 28), ("vk".into(), 32), ("vs".into(), 64), ("vz".into(), 128), ("adj-i".into(), 256)]);
        #[rustfmt::skip]
        let assert_cttcfm: FastIndexMap<String, usize> = FastIndexMap::from_iter([("v".into(), 255), ("v1".into(), 3), ("v1d".into(), 1), ("v1p".into(), 2), ("v5".into(), 28), ("v5d".into(), 4), ("v5s".into(), 24), ("v5ss".into(), 8), ("v5sp".into(), 16), ("vk".into(), 32), ("vs".into(), 64), ("vz".into(), 128), ("adj-i".into(), 256), ("-ます".into(), 512), ("-ません".into(), 1024), ("-て".into(), 2048), ("-ば".into(), 4096), ("-く".into(), 8192), ("-た".into(), 16384), ("-ん".into(), 32768), ("-なさい".into(), 65536), ("-ゃ".into(), 131072)]);
        assert_eq!(lt.next_flag_index, 18);
        assert_eq!(lt.transforms.len(), 53);
        assert_eq!(lt.part_of_speech_to_condition_flags_map, assert_postcfm);
        assert_eq!(lt.condition_type_to_condition_flags_map, assert_cttcfm);
    }

    #[test]
    /// # Relevent
    ///
    /// [`crate::language::ja::transforms::TRANSFORMS`]
    /// [`crate::language::transforms::irregular_verb_suffix_inflections`]
    fn rules() {
        #[rustfmt::skip]
        const JS: [usize; 53] = [ 11, 11, 17, 17, 17, 2, 16, 17, 17, 17, 16, 37, 36, 37, 16, 16, 16, 16, 16, 16, 16, 16, 1, 19, 17, 20, 35, 18, 1, 16, 39, 17, 14, 8, 18, 17, 9, 6, 8, 1, 2, 1, 41, 5, 1, 6, 15, 15, 15, 15, 11, 11, 11];

        let rust: Vec<(&str, usize)> = JAPANESE_TRANSFORMS_DESCRIPTOR
            .transforms
            .iter()
            .map(|(_id, transform)| (transform.name, transform.rules.len()))
            .collect();
        JS.iter().zip(rust.iter()).for_each(|(test, transform)| {
            assert_eq!(transform.1, *test, "failed on: (TF: {} )", transform.0,);
        });
    }

    #[test]
    fn transform() {
        let mut lt = LanguageTransformer::new();
        lt.add_descriptor(&JAPANESE_TRANSFORMS_DESCRIPTOR).unwrap();

        #[rustfmt::skip]
        let tests = [
            TransformedText { text: "愛しくありません".into(), conditions: 0, trace: smallvec::smallvec![] },
            TransformedText { text: "愛しくありませる".into(), conditions: 3, trace: smallvec::smallvec![TraceFrame { transform: "-ん".into(), rule_index: 0, text: "愛しくありません".into() }] },
            TransformedText { text: "愛しくありまする".into(), conditions: 64, trace: smallvec::smallvec![TraceFrame { transform: "-ん".into(), rule_index: 11, text: "愛しくありません".into() }] },
            TransformedText { text: "愛しくあります".into(), conditions: 512, trace: smallvec::smallvec![TraceFrame { transform: "negative".into(), rule_index: 17, text: "愛しくありません".into() }] },
            TransformedText { text: "愛しくありむ".into(), conditions: 28, trace: smallvec::smallvec![TraceFrame { transform: "causative".into(), rule_index: 7, text: "愛しくありませる".into() }, TraceFrame { transform: "-ん".into(), rule_index: 0, text: "愛しくありません".into() }] },
            TransformedText { text: "愛しくあります".into(), conditions: 4, trace: smallvec::smallvec![TraceFrame { transform: "potential".into(), rule_index: 4, text: "愛しくありませる".into() }, TraceFrame { transform: "-ん".into(), rule_index: 0, text: "愛しくありません".into() }] },
            TransformedText { text: "愛しくありる".into(), conditions: 3, trace: smallvec::smallvec![TraceFrame { transform: "-ます".into(), rule_index: 0, text: "愛しくあります".into() }, TraceFrame { transform: "negative".into(), rule_index: 17, text: "愛しくありません".into() }] },
            TransformedText { text: "愛しくある".into(), conditions: 4, trace: smallvec::smallvec![TraceFrame { transform: "-ます".into(), rule_index: 9, text: "愛しくあります".into() }, TraceFrame { transform: "negative".into(), rule_index: 17, text: "愛しくありません".into() }] },
            TransformedText { text: "愛しい".into(), conditions: 256, trace: smallvec::smallvec![TraceFrame { transform: "-ます".into(), rule_index: 16, text: "愛しくあります".into() }, TraceFrame { transform: "negative".into(), rule_index: 17, text: "愛しくありません".into() }] },
        ];

        let tt = lt.transform("愛しくありません");
        for (i, expected) in tests.iter().enumerate() {
            if let Some(actual) = tt.get(i) {
                assert_eq!(actual, expected);
            } else {
                panic!(
                    "rust transform result ({}) contains less transformed strings than the javascript test cases ({})",
                    tt.len(),
                    tests.len(),
                );
            }
        }
    }

    #[test]
    fn get_condition_flags_map() {
        let assert_map = ConditionFlagsMap {
            map: FastIndexMap::from_iter([
                ("v1d".to_string(), 1),
                ("v1p".to_string(), 2),
                ("v5d".to_string(), 4),
                ("v5ss".to_string(), 8),
                ("v5sp".to_string(), 16),
                ("vk".to_string(), 32),
                ("vs".to_string(), 64),
                ("vz".to_string(), 128),
                ("adj-i".to_string(), 256),
                ("-ます".to_string(), 512),
                ("-ません".to_string(), 1024),
                ("-て".to_string(), 2048),
                ("-ば".to_string(), 4096),
                ("-く".to_string(), 8192),
                ("-た".to_string(), 16384),
                ("-ん".to_string(), 32768),
                ("-なさい".to_string(), 65536),
                ("-ゃ".to_string(), 131072),
                ("v1".to_string(), 3),
                ("v5s".to_string(), 24),
                ("v5".to_string(), 28),
                ("v".to_string(), 255),
            ]),
            next_flag_index: 18,
        };

        let lt = LanguageTransformer::new();
        let conditions: Vec<ConditionMapEntry> =
            LanguageTransformDescriptor::_get_condition_entries(&JAPANESE_TRANSFORMS_DESCRIPTOR);
        let condition_flags_map: ConditionFlagsMap =
            LanguageTransformer::get_condition_flags_map(&lt, conditions, lt.next_flag_index)
                .unwrap();
        assert_eq!(condition_flags_map, assert_map);
    }

    #[test]
    fn literal_suffix_rules_compile_zero_regexes_and_prefix_whole_word_and_cycles_work() {
        use crate::{
            de::de_transforms::{
                GERMAN_EXTENDED_TRANSFORMS_DESCRIPTOR, GERMAN_TRANSFORMS_DESCRIPTOR,
            },
            es::es_transforms::SPANISH_TRANSFORMS_DESCRIPTOR,
            transforms::inflection,
        };

        // Every Japanese, Spanish, and German rule compiles with ZERO Regex instances.
        for (lang, desc) in [
            ("ja", &*JAPANESE_TRANSFORMS_DESCRIPTOR),
            ("es", &*SPANISH_TRANSFORMS_DESCRIPTOR),
            ("de", &*GERMAN_TRANSFORMS_DESCRIPTOR),
            ("de_extended", &*GERMAN_EXTENDED_TRANSFORMS_DESCRIPTOR),
        ] {
            let mut lt = LanguageTransformer::new();
            lt.add_descriptor(desc).unwrap();
            let regex_count = lt
                .transforms
                .iter()
                .flat_map(|t| t.rules.iter())
                .filter(|r| matches!(r.matcher, RuleMatcher::Regex(_)))
                .count();
            assert_eq!(regex_count, 0, "expected 0 regex rules for language {lang}");
        }

        // Verify Spanish pronominal / enclitics and German separated prefixes / participles.
        let mut es = LanguageTransformer::new();
        es.add_descriptor(&SPANISH_TRANSFORMS_DESCRIPTOR).unwrap();
        let es_cands: Vec<String> = es
            .transform("me siento")
            .into_iter()
            .map(|t| t.text.to_string())
            .collect();
        let es_refl: Vec<String> = es
            .transform("se sentir")
            .into_iter()
            .map(|t| t.text.to_string())
            .collect();
        assert!(es_refl.contains(&"sentirse".to_string()), "es_refl={es_refl:?}");
        assert!(!es_cands.is_empty());
        let es_encl: Vec<String> = es
            .transform("dándomelo")
            .into_iter()
            .map(|t| t.text.to_string())
            .collect();
        assert!(es_encl.contains(&"dar".to_string()), "es_encl={es_encl:?}");
        let es_imp: Vec<String> = es
            .transform("dime")
            .into_iter()
            .map(|t| t.text.to_string())
            .collect();
        assert!(es_imp.contains(&"decir".to_string()) || es_imp.contains(&"di".to_string()));

        let mut de = LanguageTransformer::new();
        de.add_descriptor(&GERMAN_TRANSFORMS_DESCRIPTOR).unwrap();
        let de_sep: Vec<String> = de
            .transform("macht die Tür auf")
            .into_iter()
            .map(|t| t.text.to_string())
            .collect();
        assert!(de_sep.contains(&"macht auf".to_string()), "de_sep={de_sep:?}");
        let de_part: Vec<String> = de
            .transform("aufgemacht")
            .into_iter()
            .map(|t| t.text.to_string())
            .collect();
        assert!(de_part.contains(&"aufmachen".to_string()), "de_part={de_part:?}");

        // Prefix + WholeWord + Cycle detection regression test on a small synthetic descriptor.
        static CONDS: LazyLock<ConditionMap> = LazyLock::new(|| {
            ConditionMap(IndexMap::from([
                (
                    "a",
                    Condition {
                        name: "a",
                        is_dictionary_form: true,
                        i18n: None,
                        sub_conditions: None,
                    },
                ),
                (
                    "b",
                    Condition {
                        name: "b",
                        is_dictionary_form: true,
                        i18n: None,
                        sub_conditions: None,
                    },
                ),
            ]))
        });
        static TRANS: LazyLock<TransformMap> = LazyLock::new(|| {
            TransformMap(IndexMap::from([
                (
                    "prefix_un",
                    Transform {
                        name: "un-",
                        description: None,
                        i18n: None,
                        rules: vec![inflection("un", "", &["a"], &["b"], RuleType::Prefix)],
                    },
                ),
                (
                    "whole_swap",
                    Transform {
                        name: "swap",
                        description: None,
                        i18n: None,
                        rules: vec![
                            inflection("kind", "nice", &["b"], &["b"], RuleType::WholeWord),
                            inflection("nice", "kind", &["b"], &["b"], RuleType::WholeWord),
                        ],
                    },
                ),
            ]))
        });
        static DESC: LazyLock<LanguageTransformDescriptor> = LazyLock::new(|| {
            LanguageTransformDescriptor {
                language: "test",
                conditions: &CONDS,
                transforms: &TRANS,
            }
        });

        let mut lt = LanguageTransformer::new();
        lt.add_descriptor(&DESC).unwrap();
        let out = lt.transform("unkind");
        let texts: Vec<&str> = out.iter().map(|t| t.text.as_str()).collect();
        assert!(texts.contains(&"kind"));
        assert!(texts.contains(&"nice"));
        assert_eq!(
            lt.get_user_facing_inflection_rules(&["prefix_un", "unknown"]),
            vec![
                InflectionRule {
                    name: "un-".to_string(),
                    description: None,
                },
                InflectionRule {
                    name: "unknown".to_string(),
                    description: None,
                },
            ]
        );
    }
}
