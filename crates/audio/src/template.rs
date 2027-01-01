use url::Url;

use crate::error::AudioError;
use crate::types::AudioRequest;

/// Expands Yomitan URL template placeholders (`{term}`, `{reading}`, `{language}`),
/// leaving unknown `{...}` placeholders untouched, then parses and WHATWG-normalizes via `Url::parse`.
pub fn expand_url_template(template: &str, request: &AudioRequest) -> Result<Url, AudioError> {
    let mut expanded = String::with_capacity(template.len() + 32);
    let mut rest = template;

    while let Some(open_idx) = rest.find('{') {
        expanded.push_str(&rest[..open_idx]);
        let after_open = &rest[open_idx + 1..];
        if let Some(close_idx) = after_open.find('}') {
            let key = &after_open[..close_idx];
            match key {
                "term" => expanded.push_str(&request.term),
                "reading" => expanded.push_str(&request.reading),
                "language" => expanded.push_str(&request.language),
                _ => {
                    expanded.push('{');
                    expanded.push_str(key);
                    expanded.push('}');
                }
            }
            rest = &after_open[close_idx + 1..];
        } else {
            expanded.push_str(&rest[open_idx..]);
            rest = "";
            break;
        }
    }
    expanded.push_str(rest);

    Url::parse(&expanded).map_err(|source| AudioError::InvalidUrl {
        url: expanded,
        source,
    })
}
