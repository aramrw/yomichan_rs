use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, Write};
use std::path::Path;

use clap::{Args, Subcommand};
use deinflector::matcher::{eszett_variants, find_matched_token_indices_with_fallback};
use deinflector::multi_language_transformer::MultiLanguageTransformer;
use deinflector::transformer::{TraceFrame, TransformedText};
use serde::{Deserialize, Serialize};
use yomichan_rs::database::dictionary_database::DictionaryDatabase;

#[derive(Args, Debug)]
pub struct DeinflectArgs {
    #[command(subcommand)]
    pub command: DeinflectCommand,
}

#[derive(Subcommand, Debug)]
pub enum DeinflectCommand {
    /// Run a persistent NDJSON stdin/stdout server compatible with the Anki highlighter addon
    Serve,
    /// Match sentence tokens against a target dictionary headword
    Match {
        /// Language ISO code (e.g. es, de, en, ja)
        #[arg(short, long, default_value = "es")]
        lang: String,
        /// Target dictionary form to match against
        #[arg(short, long)]
        target: String,
        /// Tokens from the sentence
        #[arg(required = true)]
        tokens: Vec<String>,
    },
    /// Deinflect one or more words using algorithmic rules (and optional read-only .ycd DB)
    Word {
        /// Language ISO code (e.g. es, de, en, ja)
        #[arg(short, long, default_value = "es")]
        lang: String,
        /// Words to deinflect
        #[arg(required = true)]
        words: Vec<String>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum ServeRequest {
    Ping,
    Deinflect {
        #[serde(default = "default_lang")]
        lang: String,
        word: String,
    },
    Match {
        #[serde(default = "default_lang")]
        lang: String,
        target: String,
        tokens: Vec<String>,
        #[serde(default)]
        separators: Option<Vec<String>>,
    },
}

fn default_lang() -> String {
    "es".to_string()
}

#[derive(Serialize)]
struct DeinflectEntry {
    source: String,
    candidates: Vec<TransformedText>,
}

#[derive(Serialize)]
struct MatchResponse {
    ok: bool,
    matched_indices: Vec<usize>,
    matched_tokens: Vec<String>,
}

#[derive(Serialize)]
struct ServeDeinflectResponse {
    ok: bool,
    word: String,
    candidates: Vec<TransformedText>,
}

#[derive(Serialize)]
struct ServeOkResponse {
    ok: bool,
}

#[derive(Serialize)]
struct ServeErrorResponse {
    ok: bool,
    error: String,
}

/// Optional read-only `.ycd` database backing dictionary `non-lemma` deinflection redirects.
pub struct DictDeinflector {
    db: DictionaryDatabase,
    allowed_cache: RefCell<HashMap<String, Option<HashSet<String>>>>,
}

impl DictDeinflector {
    pub fn open_optional(path: Option<&Path>) -> Option<Self> {
        let p = path?;
        if !p.is_file() {
            eprintln!(
                "Warning: deinflect DB path does not exist, using algorithmic rules only: {}",
                p.display()
            );
            return None;
        }
        match DictionaryDatabase::try_open_read_only(p) {
            Ok(db) => Some(Self {
                db,
                allowed_cache: RefCell::new(HashMap::new()),
            }),
            Err(err) => {
                eprintln!(
                    "Warning: failed to open .ycd database read-only ({}), using algorithmic rules only: {err}",
                    p.display()
                );
                None
            }
        }
    }

    fn allowed_dicts_for(&self, lang: &str) -> Option<HashSet<String>> {
        let key = lang.to_ascii_lowercase();
        if let Some(cached) = self.allowed_cache.borrow().get(&key) {
            return cached.clone();
        }
        let resolved = self
            .db
            .deinflection_dictionaries_for_language(&key)
            .ok()
            .flatten();
        self.allowed_cache.borrow_mut().insert(key, resolved.clone());
        resolved
    }

    fn lookup_variants(lang: &str, token: &str) -> Vec<String> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let mut push = |s: String| {
            if !s.is_empty() && seen.insert(s.clone()) {
                out.push(s);
            }
        };
        push(trimmed.to_string());
        let lower = trimmed.to_lowercase();
        push(lower.clone());
        if lang == "de" {
            for variant in eszett_variants(&lower) {
                push(variant);
            }
        }
        out
    }

    pub fn token_matches_dictionary(&self, lang: &str, token: &str, target_forms: &HashSet<String>) -> bool {
        let allowed = self.allowed_dicts_for(lang);
        for variant in Self::lookup_variants(lang, token) {
            let Ok(redirects) = self.db.find_deinflection_forms(&variant, allowed.as_ref()) else {
                continue;
            };
            for (form_of, _) in redirects {
                let lower = form_of.trim().to_lowercase();
                if target_forms.contains(&lower) {
                    return true;
                }
                if lang == "de"
                    && eszett_variants(&lower)
                        .iter()
                        .any(|v| target_forms.contains(v))
                {
                    return true;
                }
            }
        }
        false
    }

    pub fn append_dictionary_candidates(
        &self,
        lang: &str,
        word: &str,
        candidates: &mut Vec<TransformedText>,
    ) {
        let allowed = self.allowed_dicts_for(lang);
        let mut seen: HashSet<String> = candidates
            .iter()
            .map(|c| c.text.as_str().to_lowercase())
            .collect();
        for variant in Self::lookup_variants(lang, word) {
            let Ok(redirects) = self.db.find_deinflection_forms(&variant, allowed.as_ref()) else {
                continue;
            };
            for (form_of, rules) in redirects {
                let key = form_of.trim().to_lowercase();
                if key.is_empty() || !seen.insert(key) {
                    continue;
                }
                let trace = if rules.is_empty() {
                    Vec::new()
                } else {
                    vec![TraceFrame {
                        transform: rules.join(" ").into(),
                        rule_index: 0,
                        text: form_of.as_str().into(),
                    }]
                };
                candidates.push(TransformedText {
                    text: form_of.into(),
                    conditions: 0,
                    trace: trace.into(),
                });
            }
        }
    }
}

fn deinflect_word(
    mlt: &MultiLanguageTransformer,
    dict_db: Option<&DictDeinflector>,
    lang: &str,
    word: &str,
) -> Vec<TransformedText> {
    let mut candidates = mlt.transform(lang, &word.to_lowercase());
    if let Some(db) = dict_db {
        db.append_dictionary_candidates(lang, word, &mut candidates);
    }
    candidates
}

fn match_tokens(
    mlt: &MultiLanguageTransformer,
    dict_db: Option<&DictDeinflector>,
    lang: &str,
    target: &str,
    tokens: &[String],
    separators: Option<&[String]>,
) -> Vec<usize> {
    find_matched_token_indices_with_fallback(
        mlt,
        lang,
        target,
        tokens,
        separators,
        |tok, target_forms| match dict_db {
            Some(db) => db.token_matches_dictionary(lang, tok, target_forms),
            None => false,
        },
    )
}

pub fn run(args: DeinflectArgs, db_path: Option<&Path>, json_out: bool) -> anyhow::Result<()> {
    let mlt = MultiLanguageTransformer::extended();
    let dict_db = DictDeinflector::open_optional(db_path);

    match args.command {
        DeinflectCommand::Serve => {
            run_serve(&mlt, dict_db.as_ref());
            Ok(())
        }
        DeinflectCommand::Match {
            lang,
            target,
            tokens,
        } => {
            let matched_indices =
                match_tokens(&mlt, dict_db.as_ref(), &lang, &target, &tokens, None);
            if json_out {
                let matched_tokens: Vec<String> = matched_indices
                    .iter()
                    .map(|&i| tokens[i].clone())
                    .collect();
                let resp = MatchResponse {
                    ok: true,
                    matched_indices,
                    matched_tokens,
                };
                println!("{}", serde_json::to_string(&resp)?);
            } else {
                for idx in matched_indices {
                    println!("{idx}\t{}", tokens[idx]);
                }
            }
            Ok(())
        }
        DeinflectCommand::Word { lang, words } => {
            if json_out {
                let entries: Vec<DeinflectEntry> = words
                    .iter()
                    .map(|w| DeinflectEntry {
                        source: w.clone(),
                        candidates: deinflect_word(&mlt, dict_db.as_ref(), &lang, w),
                    })
                    .collect();
                println!("{}", serde_json::to_string(&entries)?);
            } else {
                for word in &words {
                    let results = deinflect_word(&mlt, dict_db.as_ref(), &lang, word);
                    if words.len() > 1 {
                        println!("{word}:");
                    }
                    let mut seen = HashSet::new();
                    for res in results {
                        if seen.insert(res.text.clone()) {
                            let chain: Vec<&str> =
                                res.trace.iter().map(|f| f.transform.as_ref()).collect();
                            if chain.is_empty() {
                                println!("  {}", res.text);
                            } else {
                                println!("  {} ({})", res.text, chain.join(" -> "));
                            }
                        }
                    }
                }
            }
            Ok(())
        }
    }
}

fn run_serve(mlt: &MultiLanguageTransformer, dict_db: Option<&DictDeinflector>) {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(err) => {
                let err_resp = ServeErrorResponse {
                    ok: false,
                    error: format!("stdin read error: {err}"),
                };
                let _ = writeln!(out, "{}", serde_json::to_string(&err_resp).unwrap());
                let _ = out.flush();
                break;
            }
        };

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let response_json = match serde_json::from_str::<ServeRequest>(trimmed) {
            Ok(ServeRequest::Ping) => {
                serde_json::to_string(&ServeOkResponse { ok: true }).unwrap()
            }
            Ok(ServeRequest::Deinflect { lang, word }) => {
                let candidates = deinflect_word(mlt, dict_db, &lang, &word);
                serde_json::to_string(&ServeDeinflectResponse {
                    ok: true,
                    word,
                    candidates,
                })
                .unwrap()
            }
            Ok(ServeRequest::Match {
                lang,
                target,
                tokens,
                separators,
            }) => {
                let matched_indices = match_tokens(
                    mlt,
                    dict_db,
                    &lang,
                    &target,
                    &tokens,
                    separators.as_deref(),
                );
                let matched_tokens: Vec<String> = matched_indices
                    .iter()
                    .map(|&i| tokens[i].clone())
                    .collect();
                serde_json::to_string(&MatchResponse {
                    ok: true,
                    matched_indices,
                    matched_tokens,
                })
                .unwrap()
            }
            Err(err) => serde_json::to_string(&ServeErrorResponse {
                ok: false,
                error: format!("invalid request: {err}"),
            })
            .unwrap(),
        };

        if writeln!(out, "{response_json}").is_err() || out.flush().is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yomichan_rs::database::dictionary_database::DatabaseTermEntry;
    use yomichan_rs::settings::core::{DictionaryOptions, YomichanOptions};
    use yomichanrs_importer::structured_content::{
        TermGlossaryDeinflection, TermGlossaryGroupType,
    };

    fn create_test_db() -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("ycd_cli_deinf_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test.ycd");
        let db = DictionaryDatabase::try_new(&db_path).unwrap();

        let make_entry = |id: &str, dict: &str, expr: &str, form_of: &str, rules: &[&str]| {
            DatabaseTermEntry {
                id: id.to_string(),
                expression: expr.to_string(),
                reading: String::new(),
                expression_reverse: expr.chars().rev().collect(),
                reading_reverse: String::new(),
                definition_tags: Some("non-lemma".to_string()),
                tags: None,
                rules: "n".to_string(),
                score: 0,
                glossary: vec![TermGlossaryGroupType::Deinflection(
                    TermGlossaryDeinflection {
                        form_of: form_of.into(),
                        rules: rules.iter().map(|r| (*r).into()).collect(),
                    },
                )],
                sequence: Some(0),
                term_tags: None,
                dictionary: dict.to_string(),
                file_path: String::new(),
            }
        };

        let entries = [
            make_entry("1", "wty-es-en", "criados", "criada", &["plural", "masculine"]),
            make_entry("2", "wty-de-en", "Häuser", "Haus", &["nominative", "plural"]),
        ];
        {
            let conn = db.conn.lock();
            for entry in &entries {
                let blob = native_model::encode(entry).unwrap();
                conn.execute(
                    "INSERT INTO terms (id, expression, reading, expression_reverse, reading_reverse, sequence, dictionary, data)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    rusqlite::params![
                        entry.id,
                        entry.expression,
                        entry.reading,
                        entry.expression_reverse,
                        entry.reading_reverse,
                        entry.sequence.unwrap_or(0) as i64,
                        entry.dictionary,
                        blob,
                    ],
                )
                .unwrap();
            }
        }

        let mut opts = YomichanOptions::new();
        {
            let es_pf = opts.get_current_profile().unwrap();
            let mut g = es_pf.write();
            g.set_language("es");
            g.dictionaries_mut().insert(
                "wty-es-en".to_string(),
                DictionaryOptions::new("wty-es-en".to_string()),
            );
        }
        opts.create_new_profile("German").unwrap();
        {
            let de_pf = opts.find_profile_by_name("German").unwrap();
            let mut g = de_pf.write();
            g.set_language("de");
            g.dictionaries_mut().clear();
            g.dictionaries_mut().insert(
                "wty-de-en".to_string(),
                DictionaryOptions::new("wty-de-en".to_string()),
            );
        }
        db.set_settings(&opts.encode_json().unwrap()).unwrap();
        (dir, db_path)
    }

    #[test]
    fn matches_via_dictionary_redirects_and_scopes_by_language() {
        let (dir, db_path) = create_test_db();
        let mlt = MultiLanguageTransformer::extended();
        let dict_db = DictDeinflector::open_optional(Some(&db_path)).unwrap();

        let es_tokens: Vec<String> = ["fueron", "criados", "ayer"]
            .into_iter()
            .map(String::from)
            .collect();
        // Without DB: algorithmic rules do not match criados -> criada
        assert!(match_tokens(&mlt, None, "es", "criada", &es_tokens, None).is_empty());
        // With DB (lang=es): dictionary non-lemma redirect matches criados -> criada
        assert_eq!(
            match_tokens(&mlt, Some(&dict_db), "es", "criada", &es_tokens, None),
            vec![1]
        );
        // Cross-language scoping: German query should NOT use wty-es-en
        assert!(match_tokens(&mlt, Some(&dict_db), "de", "criada", &es_tokens, None).is_empty());

        // German umlaut plural redirect Häuser -> Haus
        let de_tokens: Vec<String> = ["große", "Häuser"].into_iter().map(String::from).collect();
        assert_eq!(
            match_tokens(&mlt, Some(&dict_db), "de", "Haus", &de_tokens, None),
            vec![1]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
