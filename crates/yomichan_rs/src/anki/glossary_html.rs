use std::collections::HashMap;
use std::fmt::Write as _;

use indexmap::IndexMap;

use crate::models::dictionary::TermDictionaryEntry;

const LENGTH_PROPERTIES: &[&str] = &[
    "min-height",
    "max-height",
    "height",
    "min-width",
    "max-width",
    "width",
    "padding",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "margin",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "gap",
    "row-gap",
    "column-gap",
    "font-size",
    "border-width",
    "border-radius",
    "top",
    "right",
    "bottom",
    "left",
    "letter-spacing",
    "word-spacing",
    "text-indent",
];

/// Scopes a dictionary's raw CSS to `.yomitan-glossary [data-dictionary="..."]`
/// and normalizes rules to match Chromium CSSOM serialization used by Yomitan's Anki export.
pub fn scope_dictionary_css(raw_css: &str, dictionary: &str) -> String {
    if raw_css.trim().is_empty() {
        return String::new();
    }

    let stripped = strip_css_comments(raw_css);
    let prefix = format!(
        ".yomitan-glossary [data-dictionary=\"{}\"] ",
        escape_css_attr_string(dictionary)
    );

    let bytes = stripped.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut rules = Vec::new();

    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }

        if bytes[i] == b'@' {
            i = skip_at_rule(&stripped, i);
            continue;
        }

        let Some((brace_pos, block_end)) = find_rule_block(&stripped, i) else {
            break;
        };

        let raw_selector = &stripped[i..brace_pos];
        let raw_body = &stripped[brace_pos + 1..block_end];
        i = block_end + 1;

        let scoped_selector = scope_selector(raw_selector, &prefix);
        if scoped_selector.is_empty() {
            continue;
        }

        let normalized_body = normalize_declarations(raw_body);
        if normalized_body.is_empty() {
            continue;
        }

        rules.push(format!("{scoped_selector} {{ {normalized_body} }}"));
    }

    rules.join("\n")
}

fn strip_css_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut quote: Option<u8> = None;

    while i < len {
        let b = bytes[i];
        if let Some(q) = quote {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            if b == b'\\' && i + 1 < len {
                let next_ch = input[i + 1..].chars().next().unwrap();
                out.push(next_ch);
                i += 1 + next_ch.len_utf8();
                continue;
            }
            if b == q {
                quote = None;
            }
            i += ch.len_utf8();
            continue;
        }

        if b == b'"' || b == b'\'' {
            quote = Some(b);
            out.push(b as char);
            i += 1;
            continue;
        }

        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = if i + 1 < len { i + 2 } else { len };
            continue;
        }

        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn skip_at_rule(css: &str, start: usize) -> usize {
    let bytes = css.as_bytes();
    let len = bytes.len();
    let mut i = start;
    let mut quote: Option<u8> = None;
    let mut depth = 0usize;

    while i < len {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < len {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }

        match b {
            b'"' | b'\'' => quote = Some(b),
            b'{' => depth += 1,
            b'}' => {
                if depth > 0 {
                    depth -= 1;
                    if depth == 0 {
                        return i + 1;
                    }
                }
            }
            b';' if depth == 0 => return i + 1,
            _ => {}
        }
        i += 1;
    }

    len
}

fn find_rule_block(css: &str, start: usize) -> Option<(usize, usize)> {
    let bytes = css.as_bytes();
    let len = bytes.len();
    let mut i = start;
    let mut quote: Option<u8> = None;
    let mut open_brace = None;
    let mut depth = 0usize;

    while i < len {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < len {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }

        match b {
            b'"' | b'\'' => quote = Some(b),
            b'{' => {
                if depth == 0 {
                    open_brace = Some(i);
                }
                depth += 1;
            }
            b'}' => {
                if depth > 0 {
                    depth -= 1;
                    if depth == 0 {
                        return open_brace.map(|open| (open, i));
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }

    None
}

fn escape_css_attr_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out
}

fn normalize_selector_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut bracket_depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut prev_ws = false;

    while i < len {
        let b = bytes[i];
        if let Some(q) = quote {
            let ch = raw[i..].chars().next().unwrap();
            if b == b'\\' && i + 1 < len {
                out.push(ch);
                let next_ch = raw[i + 1..].chars().next().unwrap();
                out.push(next_ch);
                i += 1 + next_ch.len_utf8();
                continue;
            }
            if b == q {
                quote = None;
                if bracket_depth > 0 && q == b'\'' {
                    out.push('"');
                } else {
                    out.push(ch);
                }
            } else if bracket_depth > 0 && q == b'\'' && b == b'"' {
                out.push_str("\\\"");
            } else {
                out.push(ch);
            }
            i += ch.len_utf8();
            prev_ws = false;
            continue;
        }

        if b == b'"' || b == b'\'' {
            quote = Some(b);
            if bracket_depth > 0 && b == b'\'' {
                out.push('"');
            } else {
                out.push(b as char);
            }
            prev_ws = false;
            i += 1;
            continue;
        }

        if b.is_ascii_whitespace() {
            if !prev_ws && !out.is_empty() {
                out.push(' ');
                prev_ws = true;
            }
            i += 1;
            continue;
        }

        prev_ws = false;
        if b == b'[' {
            bracket_depth += 1;
        } else if b == b']' && bracket_depth > 0 {
            bracket_depth -= 1;
        }

        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out.trim().to_string()
}

fn scope_selector(raw_selector: &str, prefix: &str) -> String {
    let normalized = normalize_selector_text(raw_selector);
    if normalized.is_empty() {
        return String::new();
    }

    // Matches Yomitan's addScopeToCssLegacy: split on top-level/all commas and prepend scope.
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut quote: Option<u8> = None;
    let bytes = normalized.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if let Some(q) = quote {
            if b == q && (idx == 0 || bytes[idx - 1] != b'\\') {
                quote = None;
            }
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b',' {
            let part = normalized[start..idx].trim();
            if !part.is_empty() {
                parts.push(format!("{prefix}{part}"));
            }
            start = idx + 1;
        }
    }
    let tail = normalized[start..].trim();
    if !tail.is_empty() {
        parts.push(format!("{prefix}{tail}"));
    }

    parts.join(", ")
}

fn normalize_declarations(raw_body: &str) -> String {
    let mut decls: IndexMap<String, String> = IndexMap::new();

    for decl in split_declarations(raw_body) {
        let Some((raw_prop, raw_val)) = decl.split_once(':') else {
            continue;
        };
        let prop = raw_prop.trim().to_ascii_lowercase();
        if prop.is_empty() {
            continue;
        }
        let val = normalize_css_value(&prop, raw_val);
        if val.is_empty() {
            continue;
        }
        decls.insert(prop, val);
    }

    decls
        .into_iter()
        .map(|(prop, val)| format!("{prop}: {val};"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn split_declarations(body: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let bytes = body.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    let mut paren_depth = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }

        match b {
            b'"' | b'\'' => quote = Some(b),
            b'(' => paren_depth += 1,
            b')' if paren_depth > 0 => paren_depth -= 1,
            b';' if paren_depth == 0 => {
                let piece = body[start..i].trim();
                if !piece.is_empty() {
                    parts.push(piece);
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }

    let tail = body[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

fn collapse_value_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    let mut prev_ws = false;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            let ch = raw[i..].chars().next().unwrap();
            out.push(ch);
            if b == b'\\' && i + 1 < bytes.len() {
                let next_ch = raw[i + 1..].chars().next().unwrap();
                out.push(next_ch);
                i += 1 + next_ch.len_utf8();
                continue;
            }
            if b == q {
                quote = None;
            }
            i += ch.len_utf8();
            prev_ws = false;
            continue;
        }

        if b == b'"' || b == b'\'' {
            quote = Some(b);
            out.push(b as char);
            prev_ws = false;
            i += 1;
            continue;
        }

        if b.is_ascii_whitespace() {
            if !prev_ws && !out.is_empty() {
                out.push(' ');
                prev_ws = true;
            }
            i += 1;
            continue;
        }

        prev_ws = false;
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out.trim().to_string()
}

fn normalize_css_value(prop: &str, raw_val: &str) -> String {
    let collapsed = collapse_value_whitespace(raw_val);
    if collapsed.is_empty() {
        return collapsed;
    }

    let is_length_prop = LENGTH_PROPERTIES.contains(&prop);
    let mut out = String::with_capacity(collapsed.len() + 8);
    let bytes = collapsed.as_bytes();
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    let mut paren_depth = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            let ch = collapsed[i..].chars().next().unwrap();
            out.push(ch);
            if b == b'\\' && i + 1 < bytes.len() {
                let next_ch = collapsed[i + 1..].chars().next().unwrap();
                out.push(next_ch);
                i += 1 + next_ch.len_utf8();
                continue;
            }
            if b == q {
                quote = None;
            }
            i += ch.len_utf8();
            continue;
        }

        if b == b'"' || b == b'\'' {
            quote = Some(b);
            out.push(b as char);
            i += 1;
            continue;
        }

        if b == b'(' {
            paren_depth += 1;
            out.push('(');
            i += 1;
            continue;
        }
        if b == b')' {
            if paren_depth > 0 {
                paren_depth -= 1;
            }
            out.push(')');
            i += 1;
            continue;
        }

        if b.is_ascii_whitespace() {
            out.push(' ');
            i += 1;
            continue;
        }

        // Read a non-whitespace token up to whitespace, '(', ')', or quote
        let tok_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'('
            && bytes[i] != b')'
            && bytes[i] != b'"'
            && bytes[i] != b'\''
        {
            let ch = collapsed[i..].chars().next().unwrap();
            i += ch.len_utf8();
        }
        let token = &collapsed[tok_start..i];

        if paren_depth == 0 {
            if is_length_prop && token == "0" {
                out.push_str("0px");
                continue;
            }
            if let Some(rgb) = hex_token_to_rgb(token) {
                out.push_str(&rgb);
                continue;
            }
        }

        out.push_str(token);
    }

    if prop == "counter-reset" {
        let mut iter = out.split_whitespace();
        if let (Some(ident), None) = (iter.next(), iter.next()) {
            if !ident.eq_ignore_ascii_case("none") {
                out.push_str(" 0");
            }
        }
    } else if prop == "counter-increment" {
        let mut iter = out.split_whitespace();
        if let (Some(ident), None) = (iter.next(), iter.next()) {
            if !ident.eq_ignore_ascii_case("none") {
                out.push_str(" 1");
            }
        }
    }

    out
}

fn hex_token_to_rgb(token: &str) -> Option<String> {
    let hex = token.strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let (r, g, b) = match hex.len() {
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            (r, g, b)
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            (r, g, b)
        }
        _ => return None,
    };
    Some(format!("rgb({r}, {g}, {b})"))
}

/// Normalizes pre-rendered HTML from a stored glossary entry so older `.ycd` databases
/// match Yomitan Chrome's DOM attribute ordering and external anchor structure without re-import.
pub fn normalize_glossary_entry_html(html: &str) -> String {
    if html.is_empty() {
        return String::new();
    }

    let reordered = reorder_html_attributes(html);
    wrap_external_links(&reordered)
}

fn reorder_html_attributes(html: &str) -> String {
    let mut out = String::with_capacity(html.len() + 16);
    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        if bytes[i] != b'<' {
            let start = i;
            while i < len && bytes[i] != b'<' {
                i += 1;
            }
            out.push_str(&html[start..i]);
            continue;
        }

        // Comment or closing tag or declaration: copy verbatim
        if i + 1 < len && (bytes[i + 1] == b'/' || bytes[i + 1] == b'!' || bytes[i + 1] == b'?') {
            if let Some(gt) = find_tag_close(html, i) {
                out.push_str(&html[i..=gt]);
                i = gt + 1;
            } else {
                out.push_str(&html[i..]);
                break;
            }
            continue;
        }

        let Some(gt) = find_tag_close(html, i) else {
            out.push_str(&html[i..]);
            break;
        };

        let tag_inner = &html[i + 1..gt];
        let trimmed = tag_inner.trim_end();
        let self_closing = trimmed.ends_with('/');
        let core = if self_closing {
            trimmed[..trimmed.len() - 1].trim_end()
        } else {
            trimmed
        };

        let name_end = core
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(core.len());
        let tag_name = &core[..name_end];
        let attr_str = &core[name_end..];

        if attr_str.trim().is_empty() {
            out.push_str(&html[i..=gt]);
            i = gt + 1;
            continue;
        }

        let mut attrs = parse_tag_attributes(attr_str);
        if attrs.len() <= 1 && !attrs.iter().any(|(k, v)| k == "open" && v.is_none()) {
            out.push_str(&html[i..=gt]);
            i = gt + 1;
            continue;
        }

        for (k, v) in &mut attrs {
            if k == "open" && v.is_none() {
                *v = Some(String::new());
            }
        }

        // Stable sort by Yomitan DOM attribute order
        let mut indexed: Vec<(usize, (String, Option<String>))> =
            attrs.into_iter().enumerate().collect();
        indexed.sort_by_key(|(orig_idx, (name, _))| (attr_sort_rank(name), *orig_idx));

        out.push('<');
        out.push_str(tag_name);
        for (_, (name, val)) in indexed {
            out.push(' ');
            out.push_str(&name);
            if let Some(v) = val {
                out.push_str("=\"");
                out.push_str(&v);
                out.push('"');
            }
        }
        if self_closing {
            out.push('/');
        }
        out.push('>');
        i = gt + 1;
    }

    out
}

fn attr_sort_rank(name: &str) -> u8 {
    if name.starts_with("data-sc-") {
        0
    } else {
        match name {
            "colspan" => 1,
            "rowspan" => 2,
            "href" => 3,
            "src" => 4,
            "alt" => 5,
            "lang" => 6,
            "title" => 7,
            "open" => 8,
            "style" => 9,
            _ => 10,
        }
    }
}

fn find_tag_close(s: &str, open_pos: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = open_pos + 1;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(i),
            None => {}
        }
        i += 1;
    }
    None
}

fn parse_tag_attributes(attr_str: &str) -> Vec<(String, Option<String>)> {
    let mut attrs = Vec::new();
    let bytes = attr_str.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }

        let name_start = i;
        while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let name = attr_str[name_start..i].to_string();
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }

        if i < len && bytes[i] == b'=' {
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < len && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let val_start = i;
                while i < len && bytes[i] != q {
                    i += 1;
                }
                let val = attr_str[val_start..i].to_string();
                if i < len {
                    i += 1;
                }
                attrs.push((name, Some(val)));
            } else {
                let val_start = i;
                while i < len && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                let val = attr_str[val_start..i].to_string();
                attrs.push((name, Some(val)));
            }
        } else {
            attrs.push((name, None));
        }
    }

    attrs
}

fn wrap_external_links(html: &str) -> String {
    let mut out = String::with_capacity(html.len() + 64);
    let mut rest = html;

    while let Some(rel_open) = find_ascii_ignore_case(rest, "<a") {
        let after_a = &rest[rel_open + 2..];
        let is_a_tag = after_a
            .chars()
            .next()
            .is_some_and(|c| c == '>' || c.is_ascii_whitespace());
        if !is_a_tag {
            out.push_str(&rest[..rel_open + 2]);
            rest = after_a;
            continue;
        }

        out.push_str(&rest[..rel_open]);
        let tag_slice = &rest[rel_open..];
        let Some(tag_close) = find_tag_close(tag_slice, 0) else {
            out.push_str(tag_slice);
            return out;
        };

        let open_tag = &tag_slice[..=tag_close];
        let after_open = &tag_slice[tag_close + 1..];
        let Some(rel_end) = find_ascii_ignore_case(after_open, "</a>") else {
            out.push_str(tag_slice);
            return out;
        };

        let inner = &after_open[..rel_end];
        let close_end = rel_end + "</a>".len();

        let is_external = is_external_anchor_tag(open_tag);
        let already_wrapped = inner.ends_with("<span style=\"display:none;\"></span>");

        out.push_str(open_tag);
        if is_external && !already_wrapped {
            out.push_str("<span>");
            out.push_str(inner);
            out.push_str("</span><span style=\"display:none;\"></span>");
        } else {
            out.push_str(inner);
        }
        out.push_str("</a>");

        rest = &after_open[close_end..];
    }

    out.push_str(rest);
    out
}

fn is_external_anchor_tag(open_tag: &str) -> bool {
    let inner = open_tag
        .strip_prefix("<a")
        .and_then(|s| s.strip_suffix('>'))
        .unwrap_or("");
    for (name, val) in parse_tag_attributes(inner) {
        if name.eq_ignore_ascii_case("href") {
            if let Some(href) = val {
                return href.starts_with("http://") || href.starts_with("https://");
            }
        }
    }
    false
}

fn find_ascii_ignore_case(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    h.windows(n.len()).position(|w| w.eq_ignore_ascii_case(n))
}

fn escape_html_attr(val: &str) -> String {
    let mut out = String::with_capacity(val.len());
    for ch in val.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Formats a [`TermDictionaryEntry`]'s definitions into Yomitan's Anki HTML format,
/// wrapped in `<div style="text-align: left;" class="yomitan-glossary">` with per-definition
/// scoped `<style>` blocks from `styles_by_dict`.
pub fn format_glossary_html_with_styles(
    entry: &TermDictionaryEntry,
    styles_by_dict: &HashMap<String, String>,
) -> String {
    let defs_with_entries: Vec<(&str, Vec<String>)> = entry
        .definitions
        .iter()
        .filter_map(|def| {
            let htmls: Vec<String> = def
                .html_entries()
                .filter(|html| !html.trim().is_empty())
                .map(normalize_glossary_entry_html)
                .collect();
            if htmls.is_empty() {
                None
            } else {
                Some((def.dictionary.as_str(), htmls))
            }
        })
        .collect();

    if defs_with_entries.is_empty() {
        return String::new();
    }

    let mut scoped_cache: HashMap<&str, String> = HashMap::new();
    let mut out = String::from("<div style=\"text-align: left;\" class=\"yomitan-glossary\">");

    let format_entries = |out: &mut String, htmls: &[String]| {
        if htmls.len() == 1 {
            out.push_str("<span>");
            out.push_str(&htmls[0]);
            out.push_str("</span>");
        } else {
            out.push_str("<ul>");
            for h in htmls {
                out.push_str("<li><span>");
                out.push_str(h);
                out.push_str("</span></li>");
            }
            out.push_str("</ul>");
        }
    };

    if defs_with_entries.len() == 1 {
        let (dict, htmls) = &defs_with_entries[0];
        let escaped_dict = escape_html_attr(dict);
        let _ = write!(out, "<div data-dictionary=\"{escaped_dict}\">");
        format_entries(&mut out, htmls);
        out.push_str("</div>");
        append_style_tag(&mut out, dict, styles_by_dict, &mut scoped_cache);
    } else {
        out.push_str("<ol>");
        for (dict, htmls) in &defs_with_entries {
            let escaped_dict = escape_html_attr(dict);
            let _ = write!(out, "<li data-dictionary=\"{escaped_dict}\">");
            format_entries(&mut out, htmls);
            out.push_str("</li>");
            append_style_tag(&mut out, dict, styles_by_dict, &mut scoped_cache);
        }
        out.push_str("</ol>");
    }

    out.push_str("</div>");
    out
}

fn append_style_tag<'a>(
    out: &mut String,
    dict: &'a str,
    styles_by_dict: &HashMap<String, String>,
    scoped_cache: &mut HashMap<&'a str, String>,
) {
    let scoped = scoped_cache.entry(dict).or_insert_with(|| {
        styles_by_dict
            .get(dict)
            .map(|raw| scope_dictionary_css(raw, dict))
            .unwrap_or_default()
    });
    if !scoped.is_empty() {
        let _ = write!(out, "<style>{scoped}</style>");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::dictionary::{TermDefinition, TermDictionaryEntry};
    use yomichanrs_importer::dictionary_database::TermSourceMatchSource;
    use yomichanrs_importer::structured_content::TermGlossaryContentGroup;

    #[test]
    fn scope_css_handles_comments_at_supports_quotes_and_cssom_normalizations() {
        let raw = r#"
/* comment */
.tag:not([data-category$='dictionary']) .tag-label,
div[data-sc-content="tags"] span {
    min-height: 0;
    margin: 0.35em 0.3em 0.1em 0;
}
span[data-sc-content="bold-text"] {
    font-weight: bold;
    color: #2e9e2e;
    color: color-mix(in srgb, lime, var(--text-color, var(--fg, #333)));
}
div[data-sc-content="example-sentence-a"]:is(:lang(ja), :lang(zh)) {
    font-size: 1.2em;
}
ol[data-sc-content="glosses"] {
    list-style: none;
    counter-reset: gloss;
}
ol[data-sc-content="glosses"] > li {
    counter-increment: gloss;
}
div[data-sc-content="sense-label"] {
    color: #777;
}
div[data-sc-content="tags"] span {
    color: var(--text-color-light3, #777);
}
@supports selector(::details-content) {
    div[data-sc-content="preamble"] {
        display: grid;
    }
    div[data-sc-content="preamble"] > details {
        display: contents;
    }
}
div[data-sc-content="backlink"] {
    font-size: 0.7em;
    text-align: right;
}
"#;
        let scoped = scope_dictionary_css(raw, "wty-es-en");
        let lines: Vec<&str> = scoped.lines().collect();
        assert_eq!(
            lines,
            vec![
                r#".yomitan-glossary [data-dictionary="wty-es-en"] .tag:not([data-category$="dictionary"]) .tag-label, .yomitan-glossary [data-dictionary="wty-es-en"] div[data-sc-content="tags"] span { min-height: 0px; margin: 0.35em 0.3em 0.1em 0px; }"#,
                r#".yomitan-glossary [data-dictionary="wty-es-en"] span[data-sc-content="bold-text"] { font-weight: bold; color: color-mix(in srgb, lime, var(--text-color, var(--fg, #333))); }"#,
                r#".yomitan-glossary [data-dictionary="wty-es-en"] div[data-sc-content="example-sentence-a"]:is(:lang(ja), .yomitan-glossary [data-dictionary="wty-es-en"] :lang(zh)) { font-size: 1.2em; }"#,
                r#".yomitan-glossary [data-dictionary="wty-es-en"] ol[data-sc-content="glosses"] { list-style: none; counter-reset: gloss 0; }"#,
                r#".yomitan-glossary [data-dictionary="wty-es-en"] ol[data-sc-content="glosses"] > li { counter-increment: gloss 1; }"#,
                r#".yomitan-glossary [data-dictionary="wty-es-en"] div[data-sc-content="sense-label"] { color: rgb(119, 119, 119); }"#,
                r#".yomitan-glossary [data-dictionary="wty-es-en"] div[data-sc-content="tags"] span { color: var(--text-color-light3, #777); }"#,
                r#".yomitan-glossary [data-dictionary="wty-es-en"] div[data-sc-content="backlink"] { font-size: 0.7em; text-align: right; }"#,
            ]
        );
    }

    #[test]
    fn normalize_glossary_html_is_idempotent_and_reorders_attrs() {
        let old = concat!(
            r#"<ol lang="en" data-sc-content="glosses"><li><div>"#,
            r#"<div data-sc-content="tags"><span title="reflexive verb" data-sc-content="tag" data-sc-category="partOfSpeech">vr</span></div>"#,
            r#"put on</div></li></ol>"#,
            r#"<div data-sc-content="backlink"><a href="https://en.wiktionary.org/wiki/calar">Wiktionary</a> | <a href="?query=test">Local</a></div>"#
        );
        let once = normalize_glossary_entry_html(old);
        let twice = normalize_glossary_entry_html(&once);
        assert_eq!(once, twice);
        assert_eq!(
            once,
            concat!(
                r#"<ol data-sc-content="glosses" lang="en"><li><div>"#,
                r#"<div data-sc-content="tags"><span data-sc-content="tag" data-sc-category="partOfSpeech" title="reflexive verb">vr</span></div>"#,
                r#"put on</div></li></ol>"#,
                r#"<div data-sc-content="backlink"><a href="https://en.wiktionary.org/wiki/calar"><span>Wiktionary</span><span style="display:none;"></span></a> | <a href="?query=test">Local</a></div>"#
            )
        );
    }

    fn make_entry(defs: Vec<(&str, Vec<&str>)>) -> TermDictionaryEntry {
        TermDictionaryEntry {
            entry_type: TermSourceMatchSource::Term,
            is_primary: true,
            text_processor_rule_chain_candidates: vec![],
            inflection_rule_chain_candidates: vec![],
            score: 0,
            frequency_order: 0,
            dictionary_alias: "dict".to_string(),
            dictionary_index: 0,
            source_term_exact_match_count: 1,
            match_primary_reading: false,
            max_original_text_length: 4,
            headwords: vec![],
            definitions: defs
                .into_iter()
                .enumerate()
                .map(|(i, (dict, entries))| TermDefinition {
                    id: format!("d{i}"),
                    index: i,
                    headword_indices: vec![0],
                    dictionary: dict.to_string(),
                    dictionary_index: 0,
                    dictionary_alias: dict.to_string(),
                    score: 0,
                    frequency_order: 0,
                    sequences: vec![],
                    is_primary: true,
                    tags: vec![],
                    entries: entries
                        .into_iter()
                        .map(|h| TermGlossaryContentGroup { html: h.into() })
                        .collect(),
                })
                .collect(),
            pronunciations: vec![],
            frequencies: vec![],
        }
    }

    #[test]
    fn formats_single_and_multiple_definitions_with_yomitan_wrapper() {
        let mut styles = HashMap::new();
        styles.insert(
            "wty-es-en".to_string(),
            "div[data-sc-content=\"backlink\"] { text-align: right; }".to_string(),
        );

        let single = make_entry(vec![("wty-es-en", vec!["<ol><li>one</li></ol>"])]);
        assert_eq!(
            format_glossary_html_with_styles(&single, &styles),
            r#"<div style="text-align: left;" class="yomitan-glossary"><div data-dictionary="wty-es-en"><span><ol><li>one</li></ol></span></div><style>.yomitan-glossary [data-dictionary="wty-es-en"] div[data-sc-content="backlink"] { text-align: right; }</style></div>"#
        );

        let multi = make_entry(vec![
            ("wty-es-en", vec!["<div>first</div>"]),
            ("wty-es-en", vec!["<div>second</div>"]),
        ]);
        assert_eq!(
            format_glossary_html_with_styles(&multi, &styles),
            r#"<div style="text-align: left;" class="yomitan-glossary"><ol><li data-dictionary="wty-es-en"><span><div>first</div></span></li><style>.yomitan-glossary [data-dictionary="wty-es-en"] div[data-sc-content="backlink"] { text-align: right; }</style><li data-dictionary="wty-es-en"><span><div>second</div></span></li><style>.yomitan-glossary [data-dictionary="wty-es-en"] div[data-sc-content="backlink"] { text-align: right; }</style></ol></div>"#
        );
    }
}
