use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use url::Url;

use crate::error::{AudioError, AudioResult};
use crate::types::{AudioRequest, AudioSource, ResolvedAudio};

pub const DEFAULT_WIKIMEDIA_API_URL: &str = "https://commons.wikimedia.org/w/api.php";

#[derive(Deserialize)]
struct WikimediaSearchResponse {
    #[serde(default)]
    query: Option<WikimediaSearchQuery>,
}

#[derive(Deserialize)]
struct WikimediaSearchQuery {
    #[serde(default)]
    search: Vec<WikimediaSearchHit>,
}

#[derive(Deserialize)]
struct WikimediaSearchHit {
    title: String,
}

#[derive(Deserialize)]
struct WikimediaFileResponse {
    #[serde(default)]
    query: Option<WikimediaFileQuery>,
}

#[derive(Deserialize)]
struct WikimediaFileQuery {
    #[serde(default)]
    pages: HashMap<String, WikimediaFilePage>,
}

#[derive(Deserialize)]
struct WikimediaFilePage {
    #[serde(default)]
    title: String,
    #[serde(default)]
    imageinfo: Vec<WikimediaImageInfo>,
}

#[derive(Deserialize)]
struct WikimediaImageInfo {
    url: String,
    #[serde(default)]
    user: String,
}

/// Maps a language ISO 639-1/639-3 code or English name (matching Yomitan's `language-descriptors.js`)
/// to its ISO 639-3 code used by Wikimedia Commons Lingua Libre categories.
pub fn iso_to_iso639_3(language: &str) -> Option<String> {
    let key = language.trim().to_ascii_lowercase();
    if key.is_empty() {
        return None;
    }

    let mapped = match key.as_str() {
        "af" | "afr" | "afrikaans" => "afr",
        "aii" | "assyrian neo-aramaic" => "aii",
        "ar" | "ara" | "arabic" | "arabic (msa)" => "ara",
        "arz" | "arabic (egyptian)" => "arz",
        "be" | "bel" | "belarusian" => "bel",
        "bg" | "bul" | "bulgarian" => "bul",
        "br" | "bre" | "breton" => "bre",
        "cs" | "ces" | "cze" | "czech" => "ces",
        "cy" | "cym" | "wel" | "welsh" => "cym",
        "da" | "dan" | "danish" => "dan",
        "de" | "deu" | "ger" | "german" => "deu",
        "el" | "ell" | "gre" | "greek" => "ell",
        "en" | "eng" | "english" => "eng",
        "eo" | "epo" | "esperanto" => "epo",
        "es" | "spa" | "spanish" => "spa",
        "et" | "est" | "estonian" => "est",
        "eu" | "eus" | "baq" | "basque" => "eus",
        "fa" | "fas" | "per" | "persian" => "fas",
        "fi" | "fin" | "finnish" => "fin",
        "fr" | "fra" | "fre" | "french" => "fra",
        "ga" | "gle" | "irish" => "gle",
        "gd" | "gla" | "scottish gaelic" => "gla",
        "grc" | "ancient greek" => "grc",
        "gv" | "glv" | "manx" => "glv",
        "haw" | "hawaiian" => "haw",
        "he" | "iw" | "heb" | "hebrew" => "heb",
        "hi" | "hin" | "hindi" => "hin",
        "hu" | "hun" | "hungarian" => "hun",
        "hy" | "hye" | "arm" | "armenian" => "hye",
        "id" | "ind" | "indonesian" => "ind",
        "it" | "ita" | "italian" => "ita",
        "ja" | "jpn" | "japanese" => "jpn",
        "ka" | "kat" | "geo" | "georgian" => "kat",
        "kk" | "kaz" | "kazakh" => "kaz",
        "km" | "khm" | "khmer" => "khm",
        "kn" | "kan" | "kannada" => "kan",
        "ko" | "kor" | "korean" => "kor",
        "kw" | "cor" | "cornish" => "cor",
        "la" | "lat" | "latin" => "lat",
        "lo" | "lao" => "lao",
        "lv" | "lav" | "latvian" => "lav",
        "mn" | "mon" | "mongolian" => "mon",
        "mt" | "mlt" | "maltese" => "mlt",
        "nl" | "nld" | "dut" | "dutch" => "nld",
        "no" | "nb" | "nn" | "nor" | "norwegian" => "nor",
        "pl" | "pol" | "polish" => "pol",
        "pt" | "por" | "portuguese" => "por",
        "ro" | "ron" | "rum" | "romanian" => "ron",
        "ru" | "rus" | "russian" => "rus",
        "sga" | "old irish" => "sga",
        "sh" | "hbs" | "serbo-croatian" => "hbs",
        "sq" | "sqi" | "alb" | "albanian" => "sqi",
        "sv" | "swe" | "swedish" => "swe",
        "sw" | "swa" | "swahili" => "swa",
        "th" | "tha" | "thai" => "tha",
        "tl" | "fil" | "tgl" | "tagalog" | "filipino" => "tgl",
        "tok" | "toki pona" => "tok",
        "tr" | "tur" | "turkish" => "tur",
        "uk" | "ukr" | "ukrainian" => "ukr",
        "ur" | "urd" | "urdu" => "urd",
        "vi" | "vie" | "vietnamese" => "vie",
        "yi" | "yid" | "yiddish" => "yid",
        "yue" | "cantonese" => "yue",
        "zh" | "zho" | "chi" | "chinese" => "zho",
        other => {
            if other.len() == 3 && other.bytes().all(|b| b.is_ascii_alphabetic()) {
                return Some(other.to_string());
            }
            return None;
        }
    };

    Some(mapped.to_string())
}

/// Normalizes a language identifier to the Wiktionary Wikimedia Commons filename prefix (typically ISO 639-1).
pub fn normalize_wiktionary_iso(language: &str) -> Option<String> {
    let key = language.trim().to_ascii_lowercase();
    if key.is_empty() {
        return None;
    }

    let mapped = match key.as_str() {
        "afr" | "afrikaans" => "af",
        "ara" | "arabic" | "arabic (msa)" => "ar",
        "arabic (egyptian)" => "arz",
        "bel" | "belarusian" => "be",
        "bul" | "bulgarian" => "bg",
        "bre" | "breton" => "br",
        "ces" | "cze" | "czech" => "cs",
        "cym" | "wel" | "welsh" => "cy",
        "dan" | "danish" => "da",
        "deu" | "ger" | "german" => "de",
        "ell" | "gre" | "greek" => "el",
        "eng" | "english" => "en",
        "epo" | "esperanto" => "eo",
        "spa" | "spanish" => "es",
        "est" | "estonian" => "et",
        "eus" | "baq" | "basque" => "eu",
        "fas" | "per" | "persian" => "fa",
        "fin" | "finnish" => "fi",
        "fra" | "fre" | "french" => "fr",
        "gle" | "irish" => "ga",
        "gla" | "scottish gaelic" => "gd",
        "glv" | "manx" => "gv",
        "heb" | "iw" | "hebrew" => "he",
        "hin" | "hindi" => "hi",
        "hun" | "hungarian" => "hu",
        "hye" | "arm" | "armenian" => "hy",
        "ind" | "indonesian" => "id",
        "ita" | "italian" => "it",
        "jpn" | "japanese" => "ja",
        "kat" | "geo" | "georgian" => "ka",
        "kaz" | "kazakh" => "kk",
        "khm" | "khmer" => "km",
        "kan" | "kannada" => "kn",
        "kor" | "korean" => "ko",
        "cor" | "cornish" => "kw",
        "lat" | "latin" => "la",
        "lav" | "latvian" => "lv",
        "mon" | "mongolian" => "mn",
        "mlt" | "maltese" => "mt",
        "nld" | "dut" | "dutch" => "nl",
        "nb" | "nn" | "nor" | "norwegian" => "no",
        "pol" | "polish" => "pl",
        "por" | "portuguese" => "pt",
        "ron" | "rum" | "romanian" => "ro",
        "rus" | "russian" => "ru",
        "hbs" | "serbo-croatian" => "sh",
        "sqi" | "alb" | "albanian" => "sq",
        "swe" | "swedish" => "sv",
        "swa" | "swahili" => "sw",
        "tha" | "thai" => "th",
        "tgl" | "fil" | "tagalog" | "filipino" => "tl",
        "tur" | "turkish" => "tr",
        "ukr" | "ukrainian" => "uk",
        "urd" | "urdu" => "ur",
        "vie" | "vietnamese" => "vi",
        "yid" | "yiddish" => "yi",
        "cantonese" => "yue",
        "zho" | "chi" | "chinese" => "zh",
        "assyrian neo-aramaic" => "aii",
        "ancient greek" => "grc",
        "hawaiian" => "haw",
        "old irish" => "sga",
        "toki pona" => "tok",
        other => {
            if other.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                return Some(other.to_string());
            }
            return None;
        }
    };

    Some(mapped.to_string())
}

/// Maps an ISO 3166-1 alpha-2 region code (from Wiktionary filenames like `De-at-sehen.ogg`)
/// to an English display name matching Yomitan's `Intl.DisplayNames(['en'], {type: 'region'})`.
pub fn region_display_name(region_code: &str) -> String {
    let upper = region_code.trim().to_ascii_uppercase();
    let name = match upper.as_str() {
        "AR" => "Argentina",
        "AT" => "Austria",
        "AU" => "Australia",
        "BE" => "Belgium",
        "BR" => "Brazil",
        "CA" => "Canada",
        "CH" => "Switzerland",
        "CL" => "Chile",
        "CN" => "China",
        "CO" => "Colombia",
        "CZ" => "Czechia",
        "DE" => "Germany",
        "DK" => "Denmark",
        "EG" => "Egypt",
        "ES" => "Spain",
        "FI" => "Finland",
        "FR" => "France",
        "GB" | "UK" => "United Kingdom",
        "GR" => "Greece",
        "HK" => "Hong Kong",
        "IE" => "Ireland",
        "IL" => "Israel",
        "IN" => "India",
        "IT" => "Italy",
        "JP" => "Japan",
        "KR" => "South Korea",
        "MX" => "Mexico",
        "NL" => "Netherlands",
        "NO" => "Norway",
        "NZ" => "New Zealand",
        "PE" => "Peru",
        "PL" => "Poland",
        "PT" => "Portugal",
        "RU" => "Russia",
        "SE" => "Sweden",
        "TR" => "Turkey",
        "TW" => "Taiwan",
        "UA" => "Ukraine",
        "US" => "United States",
        "ZA" => "South Africa",
        _ => return upper,
    };
    name.to_string()
}

/// Validates a Wikimedia Commons filename against Yomitan's Lingua Libre pattern:
/// `^File:LL-Q\d+\s+\(<iso639_3>\)-<fileUser>-<term>\.wav$` (case-insensitive).
pub fn validate_lingua_libre_filename(
    filename: &str,
    iso639_3: &str,
    file_user: &str,
    term: &str,
) -> bool {
    let f_lower = filename.to_lowercase();
    let Some(rest) = f_lower.strip_prefix("file:ll-q") else {
        return false;
    };

    let digits_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 {
        return false;
    }
    let rest = &rest[digits_len..];

    let ws_len = rest.chars().take_while(|c| c.is_whitespace()).count();
    if ws_len == 0 {
        return false;
    }
    let ws_byte_len: usize = rest.chars().take(ws_len).map(|c| c.len_utf8()).sum();
    let rest = &rest[ws_byte_len..];

    let expected_lang = format!("({})-", iso639_3.to_lowercase());
    let Some(rest) = rest.strip_prefix(&expected_lang) else {
        return false;
    };

    let expected_suffix = format!("-{}.wav", term.to_lowercase());
    let Some(user_part) = rest.strip_suffix(&expected_suffix) else {
        return false;
    };

    user_part == file_user.to_lowercase()
}

/// Validates a Wikimedia Commons filename against Yomitan's Wiktionary pattern:
/// `^File:<iso>(-<2-letter-region>)?-<term>\d*\.ogg$` (case-insensitive).
///
/// Returns `Some(Some(region))` when a 2-letter region prefix is present, `Some(None)` when absent,
/// or `None` if the filename does not match.
pub fn parse_wiktionary_filename<'a>(
    filename: &'a str,
    iso: &str,
    term: &str,
) -> Option<Option<&'a str>> {
    let iso_lower = iso.to_lowercase();
    let term_lower = term.to_lowercase();

    let f_bytes = filename.as_bytes();
    if f_bytes.len() < 5 + iso_lower.len() + 1 + term_lower.len() + 4 {
        return None;
    }
    if !filename[..5].eq_ignore_ascii_case("file:") {
        return None;
    }

    let after_file = &filename[5..];
    let after_file_lower = after_file.to_lowercase();
    if !after_file_lower.starts_with(&iso_lower) {
        return None;
    }

    // `iso_lower` is ASCII so byte length matches in `after_file`.
    let after_iso = &after_file[iso_lower.len()..];
    let Some(after_dash) = after_iso.strip_prefix('-') else {
        return None;
    };

    // Check plain `<term><digits*>.ogg`
    if matches_term_digits_ogg(after_dash, &term_lower) {
        return Some(None);
    }

    // Check `<2-letter-region>-<term><digits*>.ogg`
    let b = after_dash.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1].is_ascii_alphabetic() && b[2] == b'-' {
        let after_region = &after_dash[3..];
        if matches_term_digits_ogg(after_region, &term_lower) {
            return Some(Some(&after_dash[..2]));
        }
    }

    None
}

fn matches_term_digits_ogg(slice: &str, term_lower: &str) -> bool {
    let lower = slice.to_lowercase();
    let Some(no_ext) = lower.strip_suffix(".ogg") else {
        return false;
    };
    let Some(trailing) = no_ext.strip_prefix(term_lower) else {
        return false;
    };
    trailing.bytes().all(|b| b.is_ascii_digit())
}

fn escape_cirrus_regex_slashes(input: &str) -> String {
    input.replace('/', "\\/")
}

pub(crate) fn resolve_lingua_libre(
    http: &reqwest::blocking::Client,
    api_base: &str,
    request: &AudioRequest,
) -> AudioResult<Vec<ResolvedAudio>> {
    let term = request.term.trim();
    if term.is_empty() {
        return Ok(Vec::new());
    }

    let iso639_3 = iso_to_iso639_3(&request.language).ok_or_else(|| {
        AudioError::UnsupportedLanguage(format!(
            "Unsupported language for Lingua Libre: '{}'",
            request.language
        ))
    })?;

    let escaped_term = escape_cirrus_regex_slashes(term);
    let srsearch = format!(
        "intitle:/-{escaped_term}.wav/i incategory:\"Lingua_Libre_pronunciation-{iso639_3}\""
    );

    resolve_wikimedia_commons(
        http,
        api_base,
        &srsearch,
        AudioSource::LinguaLibre,
        |title, user| {
            if validate_lingua_libre_filename(title, &iso639_3, user, term) {
                Some(user.to_string())
            } else {
                None
            }
        },
    )
}

pub(crate) fn resolve_wiktionary(
    http: &reqwest::blocking::Client,
    api_base: &str,
    request: &AudioRequest,
) -> AudioResult<Vec<ResolvedAudio>> {
    let term = request.term.trim();
    if term.is_empty() {
        return Ok(Vec::new());
    }

    let iso = normalize_wiktionary_iso(&request.language).ok_or_else(|| {
        AudioError::UnsupportedLanguage(format!(
            "Unsupported language for Wiktionary: '{}'",
            request.language
        ))
    })?;

    let escaped_term = escape_cirrus_regex_slashes(term);
    let srsearch = format!("intitle:/{iso}(-[a-zA-Z]{{2}})?-{escaped_term}[0123456789]*.ogg/i");

    resolve_wikimedia_commons(
        http,
        api_base,
        &srsearch,
        AudioSource::Wiktionary,
        |title, user| {
            let region_opt = parse_wiktionary_filename(title, &iso, term)?;
            let name = match region_opt {
                Some(region) => format!("({}) {}", region_display_name(region), user),
                None => user.to_string(),
            };
            Some(name)
        },
    )
}

fn resolve_wikimedia_commons(
    http: &reqwest::blocking::Client,
    api_base: &str,
    srsearch: &str,
    source: AudioSource,
    format_valid_name: impl Fn(&str, &str) -> Option<String>,
) -> AudioResult<Vec<ResolvedAudio>> {
    let search_url = Url::parse_with_params(
        api_base,
        &[
            ("action", "query"),
            ("format", "json"),
            ("list", "search"),
            ("srsearch", srsearch),
            ("srnamespace", "6"),
            ("origin", "*"),
        ],
    )
    .map_err(|err| AudioError::InvalidUrl {
        url: api_base.to_string(),
        source: err,
    })?;

    let search_resp = http.get(search_url.clone()).send()?;
    let search_status = search_resp.status();
    if !search_status.is_success() {
        return Err(AudioError::HttpStatus {
            url: search_url.to_string(),
            status: search_status.as_u16(),
        });
    }

    let search_json: WikimediaSearchResponse = search_resp.json()?;
    let hits = search_json
        .query
        .map(|q| q.search)
        .unwrap_or_default();

    if hits.is_empty() {
        return Ok(Vec::new());
    }

    let mut seen_urls = HashSet::new();
    let mut results = Vec::new();

    for chunk in hits.chunks(50) {
        let titles_param = chunk
            .iter()
            .map(|h| h.title.as_str())
            .collect::<Vec<_>>()
            .join("|");

        let info_url = Url::parse_with_params(
            api_base,
            &[
                ("action", "query"),
                ("format", "json"),
                ("titles", &titles_param),
                ("prop", "imageinfo"),
                ("iiprop", "user|url"),
                ("origin", "*"),
            ],
        )
        .map_err(|err| AudioError::InvalidUrl {
            url: api_base.to_string(),
            source: err,
        })?;

        let info_resp = http.get(info_url.clone()).send()?;
        let info_status = info_resp.status();
        if !info_status.is_success() {
            return Err(AudioError::HttpStatus {
                url: info_url.to_string(),
                status: info_status.as_u16(),
            });
        }

        let file_json: WikimediaFileResponse = info_resp.json()?;
        let Some(query) = file_json.query else {
            continue;
        };

        let mut pages_by_title: HashMap<String, WikimediaFilePage> =
            HashMap::with_capacity(query.pages.len());
        for (_, page) in query.pages {
            if !page.title.is_empty() {
                pages_by_title.insert(page.title.clone(), page);
            }
        }

        for hit in chunk {
            let Some(page) = pages_by_title.get(&hit.title) else {
                continue;
            };
            let Some(info) = page.imageinfo.first() else {
                continue;
            };
            if info.url.is_empty() {
                continue;
            }
            if let Some(display_name) = format_valid_name(&hit.title, &info.user) {
                if seen_urls.insert(info.url.clone()) {
                    results.push(ResolvedAudio {
                        url: info.url.clone(),
                        name: (!display_name.is_empty()).then_some(display_name),
                        source: source.clone(),
                        extra: Default::default(),
                    });
                }
            }
        }
    }

    Ok(results)
}
