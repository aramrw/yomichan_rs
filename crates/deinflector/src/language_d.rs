//! Core data types for text processors, term replacements, and language metadata.

use std::hash::Hash;

use fancy_regex::Regex;

use crate::transformer::LanguageTransformDescriptor;

/// This is the following function type in yomitan:
/// `export type TextProcessorFunction<T = unknown> = (str: string, setting: T) => string;`
trait TextProcessable<T> {
    fn process(str: &str, options: Vec<T>) -> String;
}

/// Information about how text should be replaced when looking up terms.
#[derive(Debug, Clone)]
pub struct FindTermsTextReplacement {
    /// Compiled regular expression used to match text to replace.
    pub pattern: Regex,
    /// The replacement string. This can contain special sequences, such as `$&`.
    pub replacement: String,
    /// Whether the replacement applies globally across the entire string.
    pub is_global: bool,
}
impl PartialEq for FindTermsTextReplacement {
    fn eq(&self, other: &Self) -> bool {
        if self.pattern.as_str() == other.pattern.as_str() && self.replacement == other.replacement
        {
            return true;
        }
        false
    }
}
impl Eq for FindTermsTextReplacement {}
impl Hash for FindTermsTextReplacement {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.pattern.as_str().hash(state);
        self.replacement.as_str().hash(state);
    }
}

/// Multiple text replacements.
///
/// In TypeScript this was `(FindTermsTextReplacement[] | null)[]`, which translates
/// to `Vec<Option<Vec<FindTermsTextReplacement>>>` in Rust.
pub type FindTermsTextReplacements = Vec<Option<Vec<FindTermsTextReplacement>>>;

/// Options controlling text deinflection and normalization during term lookup.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TextDeinflectionOptions {
    /// Optional custom regex text replacements to apply before lookup.
    pub text_replacements: Option<Vec<FindTermsTextReplacement>>,
    /// Whether to convert halfwidth characters to fullwidth.
    pub half_width: bool,
    /// Whether to convert numeric width variants.
    pub numeric: bool,
    /// Whether to convert alphabetic characters (e.g. romaji to hiragana).
    pub alphabetic: bool,
    /// Whether to convert katakana to hiragana.
    pub katakana: bool,
    /// Whether to convert hiragana to katakana.
    pub hiragana: bool,
    /// Emphatic sequence collapsing flags: `(collapse_emphatic, collapse_emphatic_full)`.
    pub emphatic: (bool, bool),
}

/// Parallel arrays of candidate [`TextDeinflectionOptions`] settings used to expand variants.
#[derive(Debug, Clone)]
pub struct TextDeinflectionOptionsArrays {
    /// Candidate text replacement lists.
    pub text_replacements: Vec<Option<Vec<FindTermsTextReplacement>>>,
    /// Candidate `half_width` flags.
    pub half_width: Vec<bool>,
    /// Candidate `numeric` flags.
    pub numeric: Vec<bool>,
    /// Candidate `alphabetic` flags.
    pub alphabetic: Vec<bool>,
    /// Candidate `katakana` flags.
    pub katakana: Vec<bool>,
    /// Candidate `hiragana` flags.
    pub hiragana: Vec<bool>,
    /// Candidate `emphatic` `(collapse_emphatic, collapse_emphatic_full)` pairs.
    pub emphatic: Vec<(bool, bool)>,
}

/// A setting value passed to a [`TextProcessor`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TextProcessorSetting {
    /// Simple boolean toggle.
    Bool(bool),
    /// Integer parameter.
    Int(i64),
    /// String parameter.
    String(String),
    /// Emphatic collapsing flags `(collapse_emphatic, collapse_emphatic_full)`.
    Emphatic(bool, bool),
    /// Full deinflection option bundle.
    Deinflection(TextDeinflectionOptions),
    /// Bidirectional conversion mode.
    BiDirectional(BidirectionalPreProcessorOptions),
}

/// Text `pre-` & `post-`processors are used during the translation process to
/// create alternate versions of the input text to search for.
///
/// This can be helpful when the input text doesn't exactly
/// match the term or expression found in the database.
///
/// When a language has multiple processors, the translator will generate
/// variants of the text by applying all combinations of the processors.
#[derive(Debug, Clone)]
pub struct TextProcessor {
    /// Human-readable name of the processor.
    pub name: &'static str,
    /// Short example or description of what the processor transforms.
    pub description: &'static str,
    /// Supported setting values for this processor.
    pub options: &'static [TextProcessorSetting],
    /// Function that applies the processor to an input string using a setting.
    pub process: fn(&str, TextProcessorSetting) -> String,
}

/// Function pointer signature for a typed text processor.
pub type TextProcessorFn<T> = fn(&str, T) -> String;

/// Helper function to normalize readings for a language.
pub type ReadingNormalizer = fn(&str) -> String;

/// Enumerated wrapper for all built-in text processors across supported languages.
#[derive(Debug, Clone)]
pub enum AnyTextProcessor {
    // Japanese Processors
    /// Convert halfwidth kana to fullwidth.
    ConvertHalfWidth(TextProcessor),
    /// Convert alphabetic romaji to hiragana.
    AlphabeticToHiragana(TextProcessor),
    /// Normalize combining dakuten/handakuten characters.
    NormalizeCombiningCharacters(TextProcessor),
    /// Normalize CJK compatibility characters.
    NormalizeCjkCompatibilityCharacters(TextProcessor),
    /// Normalize CJK radical characters.
    NormalizeRadicalCharacters(TextProcessor),
    /// Standardize archaic/variant kanji to modern forms.
    StandardizeKanji(TextProcessor),
    /// Convert between halfwidth and fullwidth alphanumeric characters.
    AlphanumericWidth(BidirectionalConversionPreProcessor),
    /// Convert between hiragana and katakana.
    HiraganaToKatakana(BidirectionalConversionPreProcessor),
    /// Collapse emphatic character repetitions.
    CollapseEmphatic(TextProcessor),

    // English Processors
    /// Lowercase text.
    Decapitalize(TextProcessor),
    /// Capitalize the first character of text.
    CapitalizeFirst(TextProcessor),
}

/// Mode for a bidirectional text preprocessor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BidirectionalPreProcessorOptions {
    /// Leave the text unchanged.
    Off,
    /// Apply the forward conversion.
    Direct,
    /// Apply the inverse conversion.
    Inverse,
}

/// Type alias for a [`TextProcessor`] that operates with [`BidirectionalPreProcessorOptions`].
pub type BidirectionalConversionPreProcessor = TextProcessor;

/// Marker enum representing all text processors.
pub enum AllTextProcessorsEnum {}

/// Pre- and post-processors associated with a language ISO code.
pub struct LanguageAndProcessors {
    /// Two- or three-letter ISO language code (e.g., `"ja"`, `"en"`).
    pub iso: &'static str,
    /// Ordered list of preprocessors for this language.
    pub pre: Vec<TextProcessorWithId>,
    /// Ordered list of postprocessors for this language.
    pub post: Vec<TextProcessorWithId>,
}

/// Reading normalizer function associated with a language ISO code.
pub struct LanguageAndReadingNormalizer {
    /// Two- or three-letter ISO language code.
    pub iso: &'static str,
    /// Reading normalizer function for this language.
    pub reading_normalizer: ReadingNormalizer,
}

/// A [`TextProcessor`] paired with its stable identifier string.
#[derive(Debug, Clone)]
pub struct TextProcessorWithId {
    /// Unique identifier for the processor (e.g., `"convertHalfWidthCharacters"`).
    pub id: &'static str,
    /// Processor definition.
    pub processor: TextProcessor,
}

/// Language transform descriptor paired with its ISO code.
pub struct LanguageAndTransforms {
    /// Two- or three-letter ISO language code.
    pub iso: &'static str,
    /// Transform descriptor containing rules and conditions for this language.
    pub language_transforms: LanguageTransformDescriptor,
}

/// Summary metadata describing a supported language.
#[derive(Debug, Clone)]
pub struct LanguageSummary {
    /// Display name of the language (e.g., `"Japanese"`).
    pub name: &'static str,
    /// Primary ISO 639-1/639-3 code used by Yomitan (e.g., `"ja"`, `"yue"`).
    pub iso: &'static str,
    /// ISO 639-3 three-letter code (e.g., `"jpn"`).
    pub iso639_3: &'static str,
    /// Example text in the language.
    pub example_text: &'static str,
}
