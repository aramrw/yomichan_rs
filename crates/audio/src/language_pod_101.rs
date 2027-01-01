use std::collections::HashSet;

use html5ever::parse_document;
use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use url::Url;

use crate::error::{AudioError, AudioResult};
use crate::types::{AudioRequest, AudioSource, ResolvedAudio};

#[derive(Clone, Copy)]
enum PodKind {
    Pod,
    Class,
}

struct LanguagePodSpec {
    slug: &'static str,
    kind: PodKind,
    is_japanese: bool,
}

fn lookup_language_spec(language: &str) -> Option<LanguagePodSpec> {
    let key = language.trim().to_ascii_lowercase();
    let (slug, kind, is_japanese) = match key.as_str() {
        // 26 *pod101.com languages
        "af" | "afr" | "afrikaans" => ("afrikaans", PodKind::Pod, false),
        "ar" | "arz" | "ara" | "arabic" | "arabic (msa)" | "arabic (egyptian)" => {
            ("arabic", PodKind::Pod, false)
        }
        "bg" | "bul" | "bulgarian" => ("bulgarian", PodKind::Pod, false),
        "nl" | "nld" | "dut" | "dutch" => ("dutch", PodKind::Pod, false),
        "fil" | "tl" | "tgl" | "filipino" | "tagalog" => ("filipino", PodKind::Pod, false),
        "fi" | "fin" | "finnish" => ("finnish", PodKind::Pod, false),
        "fr" | "fra" | "fre" | "french" => ("french", PodKind::Pod, false),
        "de" | "deu" | "ger" | "german" => ("german", PodKind::Pod, false),
        "el" | "ell" | "gre" | "greek" => ("greek", PodKind::Pod, false),
        "he" | "iw" | "heb" | "hebrew" => ("hebrew", PodKind::Pod, false),
        "hi" | "hin" | "hindi" => ("hindi", PodKind::Pod, false),
        "hu" | "hun" | "hungarian" => ("hungarian", PodKind::Pod, false),
        "id" | "ind" | "indonesian" => ("indonesian", PodKind::Pod, false),
        "it" | "ita" | "italian" => ("italian", PodKind::Pod, false),
        "ja" | "jpn" | "japanese" => ("japanese", PodKind::Pod, true),
        "fa" | "fas" | "per" | "persian" => ("persian", PodKind::Pod, false),
        "pl" | "pol" | "polish" => ("polish", PodKind::Pod, false),
        "pt" | "por" | "portuguese" => ("portuguese", PodKind::Pod, false),
        "ro" | "ron" | "rum" | "romanian" => ("romanian", PodKind::Pod, false),
        "ru" | "rus" | "russian" => ("russian", PodKind::Pod, false),
        "es" | "spa" | "spanish" => ("spanish", PodKind::Pod, false),
        "sw" | "swa" | "swahili" => ("swahili", PodKind::Pod, false),
        "sv" | "swe" | "swedish" => ("swedish", PodKind::Pod, false),
        "th" | "tha" | "thai" => ("thai", PodKind::Pod, false),
        "ur" | "urd" | "urdu" => ("urdu", PodKind::Pod, false),
        "vi" | "vie" | "vietnamese" => ("vietnamese", PodKind::Pod, false),

        // 8 *class101.com languages
        "yue" | "cantonese" => ("cantonese", PodKind::Class, false),
        "zh" | "zho" | "chi" | "chinese" => ("chinese", PodKind::Class, false),
        "cs" | "ces" | "cze" | "czech" => ("czech", PodKind::Class, false),
        "da" | "dan" | "danish" => ("danish", PodKind::Class, false),
        "en" | "eng" | "english" => ("english", PodKind::Class, false),
        "ko" | "kor" | "korean" => ("korean", PodKind::Class, false),
        "no" | "nb" | "nn" | "nor" | "norwegian" => ("norwegian", PodKind::Class, false),
        "tr" | "tur" | "turkish" => ("turkish", PodKind::Class, false),

        _ => return None,
    };

    Some(LanguagePodSpec {
        slug,
        kind,
        is_japanese,
    })
}

/// Computes the LanguagePod101 / LanguageClass101 dictionary endpoint URL for `language`,
/// and returns whether Japanese kana validation applies.
pub fn fetch_url_for_language(language: &str) -> AudioResult<(Url, bool)> {
    let spec = lookup_language_spec(language)
        .ok_or_else(|| AudioError::UnsupportedLanguage(language.to_string()))?;

    let suffix = match spec.kind {
        PodKind::Pod => "pod",
        PodKind::Class => "class",
    };

    let raw = format!(
        "https://www.{}{}101.com/learningcenter/reference/dictionary_post",
        spec.slug, suffix
    );
    let url = Url::parse(&raw).map_err(|source| AudioError::InvalidUrl { url: raw, source })?;
    Ok((url, spec.is_japanese))
}

/// Parses a LanguagePod101 `dictionary_post` HTML response into deduplicated [`ResolvedAudio`] entries.
pub fn parse_dictionary_html(
    html: &str,
    base_url: &Url,
    request: &AudioRequest,
    is_japanese: bool,
) -> Vec<ResolvedAudio> {
    let dom = parse_document(RcDom::default(), Default::default())
        .from_utf8()
        .read_from(&mut html.as_bytes())
        .expect("in-memory byte slice read cannot fail");

    let mut rows = Vec::new();
    collect_elements_by_class(&dom.document, "dc-result-row", &mut rows);

    let mut seen_urls = HashSet::new();
    let mut results = Vec::new();

    for row in rows {
        let Some(audio_el) = find_first_element_by_tag(&row, "audio") else {
            continue;
        };
        let Some(source_el) = find_first_element_by_tag(&audio_el, "source") else {
            continue;
        };
        let Some(raw_src) = get_attribute(&source_el, "src") else {
            continue;
        };

        if !validate_row(&row, request, is_japanese) {
            continue;
        }

        let Ok(resolved_url) = base_url.join(&raw_src) else {
            continue;
        };
        let url_str = resolved_url.to_string();
        if seen_urls.insert(url_str.clone()) {
            results.push(ResolvedAudio {
                url: url_str,
                name: None,
                source: AudioSource::LanguagePod101,
                extra: Default::default(),
            });
        }
    }

    results
}

fn validate_row(row: &Handle, request: &AudioRequest, is_japanese: bool) -> bool {
    if is_japanese {
        let Some(kana_el) = find_first_element_by_class(row, "dc-vocab_kana") else {
            return false;
        };
        let html_reading = collect_text_content(&kana_el);
        if html_reading.is_empty() {
            return false;
        }
        if !request.reading.is_empty()
            && request.reading != request.term
            && request.reading != html_reading
        {
            return false;
        }
        true
    } else {
        let Some(vocab_el) = find_first_element_by_class(row, "dc-vocab") else {
            return false;
        };
        let html_vocab = collect_text_content(&vocab_el);
        html_vocab == request.term
    }
}

fn element_has_class(handle: &Handle, target_class: &str) -> bool {
    if let NodeData::Element { attrs, .. } = &handle.data {
        let attrs = attrs.borrow();
        for attr in attrs.iter() {
            if attr.name.local.as_ref() == "class" {
                return attr
                    .value
                    .split_whitespace()
                    .any(|token| token == target_class);
            }
        }
    }
    false
}

fn get_attribute(handle: &Handle, attr_name: &str) -> Option<String> {
    if let NodeData::Element { attrs, .. } = &handle.data {
        let attrs = attrs.borrow();
        for attr in attrs.iter() {
            if attr.name.local.as_ref() == attr_name {
                return Some(attr.value.to_string());
            }
        }
    }
    None
}

fn collect_elements_by_class(node: &Handle, target_class: &str, out: &mut Vec<Handle>) {
    if element_has_class(node, target_class) {
        out.push(node.clone());
    }
    for child in node.children.borrow().iter() {
        collect_elements_by_class(child, target_class, out);
    }
}

fn find_first_element_by_class(node: &Handle, target_class: &str) -> Option<Handle> {
    if element_has_class(node, target_class) {
        return Some(node.clone());
    }
    for child in node.children.borrow().iter() {
        if let Some(found) = find_first_element_by_class(child, target_class) {
            return Some(found);
        }
    }
    None
}

fn find_first_element_by_tag(node: &Handle, tag_name: &str) -> Option<Handle> {
    if let NodeData::Element { name, .. } = &node.data {
        if name.local.as_ref().eq_ignore_ascii_case(tag_name) {
            return Some(node.clone());
        }
    }
    for child in node.children.borrow().iter() {
        if let Some(found) = find_first_element_by_tag(child, tag_name) {
            return Some(found);
        }
    }
    None
}

fn collect_text_content(node: &Handle) -> String {
    let mut out = String::new();
    append_text_content(node, &mut out);
    out
}

fn append_text_content(node: &Handle, out: &mut String) {
    match &node.data {
        NodeData::Text { contents } => out.push_str(&contents.borrow()),
        _ => {
            for child in node.children.borrow().iter() {
                append_text_content(child, out);
            }
        }
    }
}
