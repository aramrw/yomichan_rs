//! Multi-language deinflection facade wrapping lazily-initialized per-language [`LanguageTransformer`](crate::transformer::LanguageTransformer) instances.

use std::sync::{Arc, OnceLock};

use rapidhash::HashMapExt as _;

use crate::{
    FastHashMap,
    de::de_transforms::{
        GERMAN_EXTENDED_TRANSFORMS_DESCRIPTOR, GERMAN_TRANSFORMS_DESCRIPTOR,
    },
    en::en_transforms::ENGLISH_TRANSFORMS_DESCRIPTOR,
    es::es_transforms::SPANISH_TRANSFORMS_DESCRIPTOR,
    ja::ja_transforms::JAPANESE_TRANSFORMS_DESCRIPTOR,
    transformer::{
        InflectionRule, InflectionRuleChain, LanguageTransformDescriptor, LanguageTransformer,
        Trace, TransformedText,
    },
};

struct LazyLanguageEntry {
    descriptor: fn() -> &'static LanguageTransformDescriptor,
    transformer: OnceLock<LanguageTransformer>,
}

impl LazyLanguageEntry {
    fn new(descriptor: fn() -> &'static LanguageTransformDescriptor) -> Arc<Self> {
        Arc::new(Self {
            descriptor,
            transformer: OnceLock::new(),
        })
    }

    fn get(&self) -> &LanguageTransformer {
        self.transformer.get_or_init(|| {
            let mut lt = LanguageTransformer::new();
            lt.add_descriptor((self.descriptor)()).unwrap();
            lt
        })
    }
}

/// Deinflection engine that dispatches transformations by ISO language code (e.g. `"ja"`, `"en"`, `"es"`, `"de"`).
#[derive(Clone)]
pub struct MultiLanguageTransformer {
    inner: FastHashMap<&'static str, Arc<LazyLanguageEntry>>,
}

impl std::fmt::Debug for MultiLanguageTransformer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MultiLanguageTransformer")
            .field("languages", &self.inner.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl Default for MultiLanguageTransformer {
    fn default() -> Self {
        let mut inner = FastHashMap::with_capacity(4);
        inner.insert("ja", LazyLanguageEntry::new(|| &*JAPANESE_TRANSFORMS_DESCRIPTOR));
        inner.insert("en", LazyLanguageEntry::new(|| &*ENGLISH_TRANSFORMS_DESCRIPTOR));
        inner.insert("de", LazyLanguageEntry::new(|| &*GERMAN_TRANSFORMS_DESCRIPTOR));
        inner.insert("es", LazyLanguageEntry::new(|| &*SPANISH_TRANSFORMS_DESCRIPTOR));
        Self { inner }
    }
}

impl MultiLanguageTransformer {
    /// Returns a transformer configured with extended standalone rules (used when no
    /// dictionary deinflection database is available, e.g. the `deinflector` CLI / Anki addon).
    pub fn extended() -> Self {
        let mut inner = FastHashMap::with_capacity(4);
        inner.insert("ja", LazyLanguageEntry::new(|| &*JAPANESE_TRANSFORMS_DESCRIPTOR));
        inner.insert("en", LazyLanguageEntry::new(|| &*ENGLISH_TRANSFORMS_DESCRIPTOR));
        inner.insert(
            "de",
            LazyLanguageEntry::new(|| &*GERMAN_EXTENDED_TRANSFORMS_DESCRIPTOR),
        );
        inner.insert("es", LazyLanguageEntry::new(|| &*SPANISH_TRANSFORMS_DESCRIPTOR));
        Self { inner }
    }

    /// Computes combined condition bitflags for `parts_of_speech` in `language`.
    ///
    /// Returns `0` if `language` has no registered transformer.
    pub fn get_condition_flags_from_parts_of_speech(
        &self,
        language: &str,
        parts_of_speech: &[String],
    ) -> usize {
        self.inner
            .get(language)
            .map(|entry| entry.get().get_condition_flags_from_parts_of_speech(parts_of_speech))
            .unwrap_or(0)
    }

    /// Computes combined condition bitflags for `condition_types` in `language`.
    ///
    /// Returns `0` if `language` has no registered transformer.
    pub fn get_condition_flags_from_condition_types(
        &self,
        language: &str,
        condition_types: &[String],
    ) -> usize {
        self.inner
            .get(language)
            .map(|entry| entry.get().get_condition_flags_from_condition_types(condition_types))
            .unwrap_or(0)
    }

    /// Computes the condition bitflag for a single `condition_type` in `language`.
    ///
    /// Returns `0` if `language` has no registered transformer.
    pub fn get_condition_flags_from_condition_type(
        &self,
        language: &str,
        condition_type: &str,
    ) -> usize {
        self.inner
            .get(language)
            .map(|entry| entry.get().get_condition_flags_from_single_condition_type(condition_type))
            .unwrap_or(0)
    }

    /// Generates all deinflected candidate forms and traces for `source_text` in `language`.
    ///
    /// If `language` is unsupported, returns a single un-transformed entry containing `source_text`.
    pub fn transform(&self, language: &str, source_text: &str) -> Vec<TransformedText> {
        match self.inner.get(language) {
            Some(entry) => entry.get().transform(source_text),
            None => vec![TransformedText::create_transformed_text(
                source_text,
                0,
                Trace::new(),
            )],
        }
    }

    /// Resolves internal `inflection_rules` names into user-facing [`InflectionRuleChain`] entries for `language`.
    pub fn get_user_facing_inflection_rules(
        &self,
        language: &str,
        inflection_rules: &[impl AsRef<str>],
    ) -> InflectionRuleChain {
        match self.inner.get(language) {
            Some(entry) => entry.get().get_user_facing_inflection_rules(inflection_rules),
            None => inflection_rules
                .iter()
                .map(|rule| InflectionRule {
                    name: rule.as_ref().to_string(),
                    description: None,
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod mlt {
    use crate::transformer::TransformedText;

    use super::MultiLanguageTransformer;
    use pretty_assertions::assert_eq as passert_eq;

    #[test]
    fn transform_jp() {
        let json: &str = include_str!("../tests/multi_language_transformer/transform.json");
        let expected: Vec<TransformedText> = serde_json::from_str(json).unwrap();
        let mlt = MultiLanguageTransformer::default();
        let res = mlt.transform("ja", "流れて");
        passert_eq!(res, expected);
    }

    #[test]
    fn transform_es() {
        let mlt = MultiLanguageTransformer::default();
        let res = mlt.transform("es", "bueno");
        assert!(res.iter().any(|c| c.text == "bueno"));
    }

    #[test]
    fn lazy_init_only_initializes_requested_languages_and_handles_unknown() {
        let mlt = MultiLanguageTransformer::default();
        assert!(mlt.inner["ja"].transformer.get().is_none());
        assert!(mlt.inner["de"].transformer.get().is_none());

        let ja = mlt.transform("ja", "食べました");
        assert!(ja.iter().any(|c| c.text == "食べる"));
        assert!(mlt.inner["ja"].transformer.get().is_some());
        assert!(mlt.inner["de"].transformer.get().is_none());

        let de = mlt.transform("de", "aufgemacht");
        assert!(de.iter().any(|c| c.text == "aufmachen"));
        assert!(mlt.inner["de"].transformer.get().is_some());

        let en = mlt.transform("en", "running");
        assert!(en.iter().any(|c| c.text == "run"));

        let es = mlt.transform("es", "pienso");
        assert!(es.iter().any(|c| c.text == "pensar"));

        let unknown = mlt.transform("xx", "hello");
        assert_eq!(unknown.len(), 1);
        assert_eq!(unknown[0].text, "hello");
        assert_eq!(unknown[0].conditions, 0);
        assert!(unknown[0].trace.is_empty());
    }

    #[test]
    fn default_is_strict_yomitan_and_extended_handles_strong_verbs() {
        let strict = MultiLanguageTransformer::default();
        let strict_de: Vec<String> = strict
            .transform("de", "wäre")
            .into_iter()
            .map(|c| c.text.to_string())
            .collect();
        assert!(
            !strict_de.iter().any(|c| c == "sein" || c == "ware"),
            "Strict default German should not produce sein/ware from wäre: {strict_de:?}"
        );

        let extended = MultiLanguageTransformer::extended();
        let ext_de: Vec<String> = extended
            .transform("de", "wäre")
            .into_iter()
            .map(|c| c.text.to_string())
            .collect();
        assert!(
            ext_de.iter().any(|c| c == "sein"),
            "Extended German should produce sein from wäre: {ext_de:?}"
        );
        assert!(
            !ext_de.iter().any(|c| c == "ware"),
            "Extended German must not produce ware from wäre: {ext_de:?}"
        );
    }
}
