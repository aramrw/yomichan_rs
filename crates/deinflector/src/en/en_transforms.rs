use std::{
    collections::HashSet,
    ops::Deref,
    str::FromStr,
    sync::{Arc, LazyLock},
};

use fancy_regex::Regex;
use indexmap::{IndexMap, IndexSet};

use crate::{
    ja::ja_transforms::{LanguageTransformerTestCase, TransformTest},
    transformer::{
        Condition, ConditionMap, DeinflectFnType, LanguageTransformDescriptor, Rule,
        RuleDeinflectFnTrait, RuleMatcher, RuleType, SuffixRule, Transform, TransformMap,
    },
    transforms::inflection,
};

fn doubled_consonant_inflection<'a: 'static>(
    consonants: &'a str,
    suffix: &'a str,
    conditions_in: &'a [&'a str],
    conditions_out: &'a [&'a str],
) -> Vec<SuffixRule> {
    let fmt = |csn: &char| format!("{csn}{csn}{suffix}");
    let inflections: Vec<SuffixRule> = consonants
        .chars()
        .map(|csn| {
            let cstr = csn.to_string().leak();
            inflection(
                &fmt(&csn),
                cstr,
                conditions_in,
                conditions_out,
                RuleType::Suffix,
            )
            .into()
        })
        .collect();
    inflections
}

#[test]
fn double_consonant_inflection() {
    use pretty_assertions::assert_eq as passert_eq;
    let mk = |sfx: &str, de: &'static str| Rule {
        rule_type: RuleType::Suffix,
        matcher: RuleMatcher::Suffix(sfx.into()),
        inflected_str: Some(sfx.into()),
        deinflected: Some(de),
        deinflect_fn: DeinflectFnType::GenericSuffix,
        conditions_in: &["v"],
        conditions_out: &["v"],
    };
    let expected = vec![
        mk("bbing", "b"),
        mk("dding", "d"),
        mk("gging", "g"),
        mk("kking", "k"),
        mk("lling", "l"),
        mk("mming", "m"),
        mk("nning", "n"),
        mk("pping", "p"),
        mk("rring", "r"),
        mk("ssing", "s"),
        mk("tting", "t"),
        mk("zzing", "z"),
    ];
    let result: Vec<Rule> = doubled_consonant_inflection("bdgklmnprstz", "ing", &["v"], &["v"]);
    passert_eq!(result, expected);
}

pub static PAST_SUFFIX_INFLECTIONS: LazyLock<Vec<SuffixRule>> = LazyLock::new(|| {
    [
        inflection("ed", "", &["v"], &["v"], RuleType::Suffix).into(), // "walked"
        inflection("ed", "e", &["v"], &["v"], RuleType::Suffix).into(), // "hoped"
        inflection("ied", "y", &["v"], &["v"], RuleType::Suffix).into(), // "tried"
        inflection("cked", "c", &["v"], &["v"], RuleType::Suffix).into(), // "frolicked"
    ]
    .into_iter()
    .chain(doubled_consonant_inflection(
        "bdgklmnprstz",
        "ed",
        &["v"],
        &["v"],
    ))
    .chain([
        inflection("laid", "lay", &["v"], &["v"], RuleType::Suffix).into(),
        inflection("paid", "pay", &["v"], &["v"], RuleType::Suffix).into(),
        inflection("said", "say", &["v"], &["v"], RuleType::Suffix).into(),
    ])
    .collect()
});

/// ["walking", "driving", "lying", "panicking"]
pub static ING_SUFFIX_INFLECTIONS: LazyLock<Vec<SuffixRule>> = LazyLock::new(|| {
    [
        inflection("ing", "", &["v"], &["v"], RuleType::Suffix).into(),
        inflection("ing", "e", &["v"], &["v"], RuleType::Suffix).into(),
        inflection("ying", "ie", &["v"], &["v"], RuleType::Suffix).into(),
        inflection("cking", "c", &["v"], &["v"], RuleType::Suffix).into(),
    ]
    .into_iter()
    .chain(doubled_consonant_inflection(
        "bdgklmnprstz",
        "ing",
        &["v"],
        &["v"],
    ))
    .collect()
});

#[test]
fn ing_suffix_inflections() {
    use pretty_assertions::assert_eq as passert_eq;
    let mk = |sfx: &str, de: &'static str| SuffixRule {
        rule_type: RuleType::Suffix,
        matcher: RuleMatcher::Suffix(sfx.into()),
        inflected_str: Some(sfx.into()),
        deinflected: Some(de),
        deinflect_fn: DeinflectFnType::GenericSuffix,
        conditions_in: &["v"],
        conditions_out: &["v"],
    };
    let expected = vec![
        mk("ing", ""),
        mk("ing", "e"),
        mk("ying", "ie"),
        mk("cking", "c"),
        mk("bbing", "b"),
        mk("dding", "d"),
        mk("gging", "g"),
        mk("kking", "k"),
        mk("lling", "l"),
        mk("mming", "m"),
        mk("nning", "n"),
        mk("pping", "p"),
        mk("rring", "r"),
        mk("ssing", "s"),
        mk("tting", "t"),
        mk("zzing", "z"),
    ];

    passert_eq!(&*ING_SUFFIX_INFLECTIONS, &expected);

    let test_words = [
        ("walking", "walk"),
        ("driving", "drive"),
        ("lying", "lie"),
        ("panicking", "panic"),
        ("rubbing", "rub"),
        ("bidding", "bid"),
        ("rigging", "rig"),
        ("trekking", "trek"),
        ("travelling", "travel"),
        ("swimming", "swim"),
        ("running", "run"),
        ("stopping", "stop"),
        ("starring", "star"),
        ("gassing", "gas"),
        ("getting", "get"),
        ("quizzing", "quiz"),
    ];
    for (rule, (inflected, expected_deinflected)) in
        ING_SUFFIX_INFLECTIONS.iter().zip(test_words.iter())
    {
        assert!(rule.matches_text(inflected));
        passert_eq!(rule.deinflect(inflected), *expected_deinflected);
    }
}

/// ["walks", "teaches", "tries"]
pub static THIRD_PERSON_SG_PRESENT_SUFFIX_INFLECTIONS: LazyLock<[SuffixRule; 3]> =
    LazyLock::new(|| {
        [
            inflection("s", "", &["v"], &["v"], RuleType::Suffix).into(),
            inflection("es", "", &["v"], &["v"], RuleType::Suffix).into(),
            inflection("ies", "y", &["v"], &["v"], RuleType::Suffix).into(),
        ]
    });

#[rustfmt::skip]
const PHRASAL_VERB_PARTICLES: [&str; 57] =
    ["aboard", "about", "above", "across", "ahead", "alongside", "apart", "around", "aside", "astray", "away", "back", "before", "behind", "below", "beneath", "besides", "between", "beyond", "by", "close", "down", "east", "west", "north", "south", "eastward", "westward", "northward", "southward", "forward", "backward", "backwards", "forwards", "home", "in", "inside", "instead", "near", "off", "on", "opposite", "out", "outside", "over", "overhead", "past", "round", "since", "through", "throughout", "together", "under", "underneath", "up", "within", "without"];
#[rustfmt::skip]
pub const PHRASAL_VERB_PREPOSITIONS: [&str; 50] =  ["aback", "about", "above", "across", "after", "against", "ahead", "along", "among", "apart", "around", "as", "aside", "at", "away", "back", "before", "behind", "below", "between", "beyond", "by", "down", "even", "for", "forth", "forward", "from", "in", "into", "of", "off", "on", "onto", "open", "out", "over", "past", "round", "through", "to", "together", "toward", "towards", "under", "up", "upon", "way", "with", "without"];

// the ordering of words in your disjunction isn’t guaranteed
pub static PARTICLES_DISJUNCTION: LazyLock<String> =
    LazyLock::new(|| PHRASAL_VERB_PARTICLES.join("|"));
pub static PHRASAL_VERB_WORD_SET: LazyLock<IndexSet<&str>> = LazyLock::new(|| {
    IndexSet::from_iter(
        PHRASAL_VERB_PARTICLES
            .into_iter()
            .chain(PHRASAL_VERB_PREPOSITIONS),
    )
});
pub static PHRASAL_VERB_WORD_DISJUNCTION: LazyLock<String> = LazyLock::new(|| {
    PHRASAL_VERB_WORD_SET
        .iter()
        .copied()
        .collect::<Vec<&str>>()
        .join("|")
});

/// https://github.com/yomidevs/yomitan/blob/4427bcf3c2de3d294b9a82aac2f97d6e72c2706c/ext/js/language/en/english-transforms.js#L72
pub static PHRASAL_VERB_INTERPOSED_OBJECT_RULE: LazyLock<Rule> = LazyLock::new(|| Rule {
    rule_type: RuleType::Other,
    matcher: RuleMatcher::Regex(
        fancy_regex::Regex::new(&format!(
            r"^\w* (?:(?!\b({})\b).)+ (?:{})",
            &*PHRASAL_VERB_WORD_DISJUNCTION, &*PARTICLES_DISJUNCTION
        ))
        .unwrap(),
    ),
    inflected_str: None,
    // deinflected is not necessary for this fn
    deinflected: None,
    deinflect_fn: DeinflectFnType::EnPhrasalVerbInterposedObjectRule,
    conditions_in: &[],
    conditions_out: &["v_phr"],
});

#[test]
fn test_phrasal_verb_interposed_object_rule() {
    use pretty_assertions::assert_eq as passert_eq;
    let expected = Rule {
        rule_type: RuleType::Other,
        matcher: RuleMatcher::Regex(
            Regex::from_str(
                r"^\w* (?:(?!\b(aboard|about|above|across|ahead|alongside|apart|around|aside|astray|away|back|before|behind|below|beneath|besides|between|beyond|by|close|down|east|west|north|south|eastward|westward|northward|southward|forward|backward|backwards|forwards|home|in|inside|instead|near|off|on|opposite|out|outside|over|overhead|past|round|since|through|throughout|together|under|underneath|up|within|without|aback|after|against|along|among|as|at|even|for|forth|from|into|of|onto|open|to|toward|towards|upon|way|with)\b).)+ (?:aboard|about|above|across|ahead|alongside|apart|around|aside|astray|away|back|before|behind|below|beneath|besides|between|beyond|by|close|down|east|west|north|south|eastward|westward|northward|southward|forward|backward|backwards|forwards|home|in|inside|instead|near|off|on|opposite|out|outside|over|overhead|past|round|since|through|throughout|together|under|underneath|up|within|without)"
            ).unwrap(),
        ),
        inflected_str: None,
        deinflected: None,
        deinflect_fn: DeinflectFnType::EnPhrasalVerbInterposedObjectRule,
        conditions_in: &[],
        conditions_out: &["v_phr"],
    };
    let result = PHRASAL_VERB_INTERPOSED_OBJECT_RULE.deref();
    passert_eq!(*result, expected);
    // no change happens in javascript as well
    let result_txt = expected.deinflect("going to walk");
    let expected_txt = "going to walk";
    passert_eq!(result_txt, expected_txt);
}

/// has deinflect_fn type of: [`DeinflectFnType::EnCreatePhrasalVerbInflection`]
/// only used in english
fn create_phrasal_verb_inflection(inflected: String, deinflected: &'static str) -> Rule {
    let matcher = RuleMatcher::Regex(
        Regex::new(&format!(
            r"^\w*{} (?:{})",
            inflected, &*PHRASAL_VERB_WORD_DISJUNCTION
        ))
        .unwrap(),
    );
    Rule {
        rule_type: RuleType::Other,
        matcher,
        inflected_str: Some(inflected.into()),
        deinflected: Some(deinflected),
        deinflect_fn: DeinflectFnType::EnCreatePhrasalVerbInflection,
        conditions_in: &["v"],
        conditions_out: &["v_phr"],
    }
}

fn create_phrasal_verb_inflections_from_suffix_inflections(
    source_rules: &[SuffixRule],
) -> Vec<Rule> {
    source_rules
        .iter()
        .flat_map(|sr| {
            let inflected_suffix = sr.matcher.pattern_str().to_string();
            let deinflected_suffix = sr.deinflected.unwrap_or("");
            vec![create_phrasal_verb_inflection(
                inflected_suffix,
                deinflected_suffix,
            )]
        })
        .collect()
}

#[test]
fn test_create_phrasal_verb_inflections_from_suffix_inflections() {
    let mk = |inflected: &str, deinflected: &'static str| Rule {
        rule_type: RuleType::Other,
        matcher: RuleMatcher::Regex(
            Regex::new(&format!(
                r"^\w*{inflected} (?:aboard|about|above|across|ahead|alongside|apart|around|aside|astray|away|back|before|behind|below|beneath|besides|between|beyond|by|close|down|east|west|north|south|eastward|westward|northward|southward|forward|backward|backwards|forwards|home|in|inside|instead|near|off|on|opposite|out|outside|over|overhead|past|round|since|through|throughout|together|under|underneath|up|within|without|aback|after|against|along|among|as|at|even|for|forth|from|into|of|onto|open|to|toward|towards|upon|way|with)"
            ))
            .unwrap(),
        ),
        inflected_str: Some(inflected.into()),
        deinflected: Some(deinflected),
        deinflect_fn: DeinflectFnType::EnCreatePhrasalVerbInflection,
        conditions_in: &["v"],
        conditions_out: &["v_phr"],
    };
    let tests = vec![
        mk("ed", ""),
        mk("ed", "e"),
        mk("ied", "y"),
        mk("cked", "c"),
        mk("bbed", "b"),
        mk("dded", "d"),
        mk("gged", "g"),
        mk("kked", "k"),
        mk("lled", "l"),
        mk("mmed", "m"),
        mk("nned", "n"),
        mk("pped", "p"),
        mk("rred", "r"),
        mk("ssed", "s"),
        mk("tted", "t"),
        mk("zzed", "z"),
        mk("laid", "lay"),
        mk("paid", "pay"),
        mk("said", "say"),
    ];
    let res = create_phrasal_verb_inflections_from_suffix_inflections(&PAST_SUFFIX_INFLECTIONS);
    assert_eq!(res.len(), tests.len(), "create_phrasal_verb_inflections_from_suffix_inflections resulting Vec<Rule> length didn't match the tests.");
    for (i, test) in tests.iter().enumerate() {
        assert_eq!(res.get(i).unwrap(), test, "failed on rule[{i}]");
    }
}

pub static ENGLISH_TRANSFORMS_DESCRIPTOR: LazyLock<LanguageTransformDescriptor> =
    LazyLock::new(|| LanguageTransformDescriptor {
        language: "en",
        conditions: &EN_CONDITIONS_MAP,
        transforms: &EN_TRANSFORMS_MAP,
    });

pub static EN_CONDITIONS_MAP: LazyLock<ConditionMap> = LazyLock::new(|| {
    ConditionMap(IndexMap::from([
        (
            "v",
            Condition {
                name: "Verb",
                is_dictionary_form: true,
                sub_conditions: Some(&["v_phr"]),
                i18n: None,
            },
        ),
        (
            "v_phr",
            Condition {
                name: "Phrasal verb",
                is_dictionary_form: true,
                sub_conditions: None,
                i18n: None,
            },
        ),
        (
            "n",
            Condition {
                name: "Noun",
                is_dictionary_form: true,
                sub_conditions: Some(&["np", "ns"]),
                i18n: None,
            },
        ),
        (
            "np",
            Condition {
                name: "Noun plural",
                is_dictionary_form: true,
                sub_conditions: None,
                i18n: None,
            },
        ),
        (
            "ns",
            Condition {
                name: "Noun singular",
                is_dictionary_form: true,
                sub_conditions: None,
                i18n: None,
            },
        ),
        (
            "adj",
            Condition {
                name: "Adjective",
                is_dictionary_form: true,
                sub_conditions: None,
                i18n: None,
            },
        ),
        (
            "adv",
            Condition {
                name: "Adverb",
                is_dictionary_form: true,
                sub_conditions: None,
                i18n: None,
            },
        ),
    ]))
});

static EN_TRANSFORMS_MAP: LazyLock<TransformMap> = LazyLock::new(|| {
    TransformMap(IndexMap::from([
        (
            "plural",
            Transform {
                name: "plural",
                description: Some("Plural form of a noun"),
                rules: vec![
                    inflection("s", "", &["np"], &["ns"], RuleType::Suffix),
                    inflection("es", "", &["np"], &["ns"], RuleType::Suffix),
                    inflection("ies", "y", &["np"], &["ns"], RuleType::Suffix),
                    inflection("ves", "fe", &["np"], &["ns"], RuleType::Suffix),
                    inflection("ves", "f", &["np"], &["ns"], RuleType::Suffix),
                ],
                i18n: None,
            },
        ),
        (
            "possessive",
            Transform {
                name: "possessive",
                description: Some("Possessive form of a noun"),
                rules: vec![
                    inflection("'s", "", &["n"], &["n"], RuleType::Suffix),
                    inflection("s'", "s", &["n"], &["n"], RuleType::Suffix),
                ],
                i18n: None,
            },
        ),
        (
            "past",
            Transform {
                name: "past",
                description: Some("Simple past tense of a verb"),
                rules: PAST_SUFFIX_INFLECTIONS
                    .clone()
                    .into_iter()
                    .map(|si| si.into())
                    .chain(create_phrasal_verb_inflections_from_suffix_inflections(
                        &PAST_SUFFIX_INFLECTIONS,
                    ))
                    .collect(),
                i18n: None,
            },
        ),
        (
            "ing",
            Transform {
                name: "ing",
                description: Some("Present participle of a verb"),
                rules: ING_SUFFIX_INFLECTIONS
                    .clone()
                    .into_iter()
                    .map(|v| v.into())
                    .chain(create_phrasal_verb_inflections_from_suffix_inflections(
                        &ING_SUFFIX_INFLECTIONS,
                    ))
                    .collect(),
                i18n: None,
            },
        ),
        (
            "3rd pers. sing. pres",
            Transform {
                name: "3rd pers. sing. pres",
                description: Some("Third person singular present tense of a verb"),
                rules: THIRD_PERSON_SG_PRESENT_SUFFIX_INFLECTIONS
                    .clone()
                    .into_iter()
                    .map(|v| v.into())
                    .chain(create_phrasal_verb_inflections_from_suffix_inflections(
                        &*THIRD_PERSON_SG_PRESENT_SUFFIX_INFLECTIONS,
                    ))
                    .collect(),
                i18n: None,
            },
        ),
        (
            "interposed object",
            Transform {
                name: "interposed object",
                description: Some("Phrasal verb with interposed object"),
                rules: vec![PHRASAL_VERB_INTERPOSED_OBJECT_RULE.clone()],
                i18n: None,
            },
        ),
        (
            "archaic",
            Transform {
                name: "archaic",
                description: Some("Archaic form of a word"),
                rules: vec![inflection("'d", "ed", &["v"], &["v"], RuleType::Suffix)],
                i18n: None,
            },
        ),
        (
            "adverb",
            Transform {
                name: "adverb",
                description: Some("Adverb form of an adjective"),
                rules: vec![
                    inflection("ly", "", &["adv"], &["adj"], RuleType::Suffix),
                    inflection("ily", "y", &["adv"], &["adj"], RuleType::Suffix),
                    inflection("ly", "le", &["adv"], &["adj"], RuleType::Suffix),
                ],
                i18n: None,
            },
        ),
        (
            "comparative",
            Transform {
                name: "comparative",
                description: Some("Comparative form of an adjective"),
                i18n: None,
                rules: vec![
                    inflection("er", "", &["adj"], &["adj"], RuleType::Suffix),
                    inflection("er", "e", &["adj"], &["adj"], RuleType::Suffix),
                    inflection("ier", "y", &["adj"], &["adj"], RuleType::Suffix),
                ]
                .into_iter()
                .chain(
                    doubled_consonant_inflection("bdgmnt", "er", &["adj"], &["adj"])
                        .into_iter()
                        .map(|sr| sr.into()),
                )
                .collect(),
            },
        ),
        (
            "superlative",
            Transform {
                name: "superlative",
                description: Some("Superlative form of an adjective"),
                rules: vec![
                    inflection("est", "", &["adj"], &["adj"], RuleType::Suffix),
                    inflection("est", "e", &["adj"], &["adj"], RuleType::Suffix),
                    inflection("iest", "y", &["adj"], &["adj"], RuleType::Suffix),
                ]
                .into_iter()
                .chain(
                    doubled_consonant_inflection("bdgmnt", "est", &["adj"], &["adj"])
                        .into_iter()
                        .map(|sr| sr.into()),
                )
                .collect(),
                i18n: None,
            },
        ),
        (
            "dropped g",
            Transform {
                name: "dropped g",
                description: Some("Dropped g in -ing form of a verb"),
                rules: vec![inflection("in'", "ing", &["v"], &["v"], RuleType::Suffix)],
                i18n: None,
            },
        ),
        (
            "-y",
            Transform {
                name: "-y",
                description: Some("Adjective formed from a verb or noun"),
                rules: vec![
                    inflection("y", "", &["adj"], &["n", "v"], RuleType::Suffix),
                    inflection("y", "e", &["adj"], &["n", "v"], RuleType::Suffix),
                ]
                .into_iter()
                .chain(
                    doubled_consonant_inflection("glmnprst", "y", &[], &["n", "v"])
                        .into_iter()
                        .map(|sr| sr.into()),
                )
                .collect(),
                i18n: None,
            },
        ),
        (
            "un-",
            Transform {
                name: "un-",
                description: Some("Negative form of an adjective, adverb, or verb"),
                rules: vec![inflection(
                    "un",
                    "",
                    &["adj", "adv", "v"],
                    &["adj", "adv", "v"],
                    RuleType::Prefix,
                )],
                i18n: None,
            },
        ),
        (
            "going-to future",
            Transform {
                name: "going-to future",
                description: Some("Going-to future tense of a verb"),
                rules: vec![inflection(
                    "going to ",
                    "",
                    &["v"],
                    &["v"],
                    RuleType::Prefix,
                )],
                i18n: None,
            },
        ),
        (
            "will future",
            Transform {
                name: "will future",
                description: Some("Will-future tense of a verb"),
                rules: vec![inflection("will ", "", &["v"], &["v"], RuleType::Prefix)],
                i18n: None,
            },
        ),
        (
            "imperative negative",
            Transform {
                name: "imperative negative",
                description: Some("Negative imperative form of a verb"),
                rules: vec![
                    inflection("don't ", "", &["v"], &["v"], RuleType::Prefix),
                    inflection("do not ", "", &["v"], &["v"], RuleType::Prefix),
                ],
                i18n: None,
            },
        ),
        (
            "-able",
            Transform {
                name: "-able",
                description: Some("Adjective formed from a verb"),
                rules: vec![
                    inflection("able", "", &["v"], &["adj"], RuleType::Suffix),
                    inflection("able", "e", &["v"], &["adj"], RuleType::Suffix),
                    inflection("iable", "y", &["v"], &["adj"], RuleType::Suffix),
                ]
                .into_iter()
                .chain(
                    doubled_consonant_inflection("bdgklmnprstz", "able", &["v"], &["adj"])
                        .into_iter()
                        .map(|sr| sr.into()),
                )
                .collect(),
                i18n: None,
            },
        ),
    ]))
});

pub(crate) static EN_TRANSFORM_TESTS: LazyLock<[&TransformTest; 2]> =
    LazyLock::new(|| [&EN_VERB_TESTS, &EN_ADJ_TESTS]);

pub(crate) static EN_VERB_TESTS: LazyLock<TransformTest> = LazyLock::new(|| TransformTest {
    term: "walk",
    sources: vec![
        LanguageTransformerTestCase {
            inner: "walked",
            rule: "v",
            reasons: vec!["past"],
        },
        LanguageTransformerTestCase {
            inner: "going to walk",
            rule: "v",
            reasons: vec!["going-to future"],
        },
        LanguageTransformerTestCase {
            inner: "will walk",
            rule: "v",
            reasons: vec!["will future"],
        },
        LanguageTransformerTestCase {
            inner: "don't walk",
            rule: "v",
            reasons: vec!["imperative negative"],
        },
        LanguageTransformerTestCase {
            inner: "do not walk",
            rule: "v",
            reasons: vec!["imperative negative"],
        },
    ],
});

pub(crate) static EN_ADJ_TESTS: LazyLock<TransformTest> = LazyLock::new(|| TransformTest {
    term: "funny",
    sources: vec![
        LanguageTransformerTestCase {
            inner: "unfunny",
            rule: "adj",
            reasons: vec!["un-"],
        },
        LanguageTransformerTestCase {
            inner: "funnier",
            rule: "adj",
            reasons: vec!["comparative"],
        },
    ],
});

/// cargo test en_transforms_test
#[cfg(test)]
pub(crate) mod entransforms {
    use crate::{
        ja::ja_transforms::{has_term_reasons, JP_TRANSFORM_TESTS},
        transformer::{LanguageTransformer, TraceFrame, TransformedText},
    };

    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn len() {
        assert_eq!(ENGLISH_TRANSFORMS_DESCRIPTOR.transforms.len(), 17);
        assert_eq!(ENGLISH_TRANSFORMS_DESCRIPTOR.conditions.len(), 7);
        //dbg!(ENGLISH_TRANSFORMS_DESCRIPTOR.transforms);
    }

    #[test]
    fn transform() {
        let mut lt = LanguageTransformer::new();
        lt.add_descriptor(&ENGLISH_TRANSFORMS_DESCRIPTOR).unwrap();

        let expected = vec![
            TransformedText {
                text: "going to walk".into(),
                conditions: 0,
                trace: smallvec::smallvec![],
            },
            TransformedText {
                text: "go to walk".into(),
                conditions: 1,
                trace: smallvec::smallvec![TraceFrame {
                    transform: "ing".into(),
                    rule_index: 16,
                    text: "going to walk".into(),
                }],
            },
            TransformedText {
                text: "goe to walk".into(),
                conditions: 1,
                trace: smallvec::smallvec![TraceFrame {
                    transform: "ing".into(),
                    rule_index: 17,
                    text: "going to walk".into(),
                }],
            },
            TransformedText {
                text: "walk".into(),
                conditions: 1,
                trace: smallvec::smallvec![TraceFrame {
                    transform: "going-to future".into(),
                    rule_index: 0,
                    text: "going to walk".into(),
                }],
            },
        ];
        let res = lt.transform("going to walk");
        assert_eq!(res, expected)
    }

    #[test]
    fn transforms() {
        let mut lt = LanguageTransformer::new();
        lt.add_descriptor(&ENGLISH_TRANSFORMS_DESCRIPTOR).unwrap();

        for (_, test) in EN_TRANSFORM_TESTS.iter().enumerate() {
            let term = test.term;
            for case in &test.sources {
                let source = case.inner;
                let rule = case.rule;
                let expected_reasons = &case.reasons;

                let result =
                    has_term_reasons(&lt, source, term, Some(rule), Some(expected_reasons));
                if let Err(e) = result {
                    panic!("Failed: {e}");
                }
            }
        }
    }
}
