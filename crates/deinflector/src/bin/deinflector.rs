//! CLI and JSON-lines server binary for `deinflector`.
//!
//! Supports single-word deinflection, sentence token matching against a target
//! dictionary form, and a persistent `serve` mode over stdin/stdout.

use std::collections::{HashSet, VecDeque};
use std::io::{self, BufRead, Write};
use std::process;

use deinflector::matcher::{find_matched_token_indices, find_matched_token_indices_with_separators};
use deinflector::multi_language_transformer::MultiLanguageTransformer;
use deinflector::transformer::TransformedText;
use serde::{Deserialize, Serialize};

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

fn print_usage() {
    eprintln!(
        "Usage:
  deinflector [--lang <iso>] [--json] <word>...
  deinflector deinflect [--lang <iso>] [--json] <word>...
  deinflector match [--lang <iso>] --target <dictionary_form> [--json] <token>...
  deinflector serve

Options:
  -l, --lang <iso>       Language ISO code (default: es)
  -t, --target <word>    Dictionary form to match against (for `match`)
      --json             Output JSON
  -h, --help             Show this help message"
    );
}

fn run_deinflect(mlt: &MultiLanguageTransformer, lang: &str, words: &[String], json_out: bool) {
    if json_out {
        let entries: Vec<DeinflectEntry> = words
            .iter()
            .map(|w| DeinflectEntry {
                source: w.clone(),
                candidates: mlt.transform(lang, &w.to_lowercase()),
            })
            .collect();
        println!("{}", serde_json::to_string(&entries).unwrap());
        return;
    }

    for word in words {
        let results = mlt.transform(lang, &word.to_lowercase());
        if words.len() > 1 {
            println!("{word}:");
        }
        let mut seen = HashSet::new();
        for res in results {
            if seen.insert(res.text.clone()) {
                let chain: Vec<&str> = res.trace.iter().map(|f| f.transform.as_ref()).collect();
                if chain.is_empty() {
                    println!("  {}", res.text);
                } else {
                    println!("  {} ({})", res.text, chain.join(" -> "));
                }
            }
        }
    }
}

fn run_match(
    mlt: &MultiLanguageTransformer,
    lang: &str,
    target: &str,
    tokens: &[String],
    json_out: bool,
) {
    let matched_indices = find_matched_token_indices(mlt, lang, target, tokens);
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
        println!("{}", serde_json::to_string(&resp).unwrap());
    } else {
        for idx in matched_indices {
            println!("{idx}\t{}", tokens[idx]);
        }
    }
}

fn run_serve(mlt: &MultiLanguageTransformer) {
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
            Ok(ServeRequest::Ping) => serde_json::to_string(&ServeOkResponse { ok: true }).unwrap(),
            Ok(ServeRequest::Deinflect { lang, word }) => {
                let candidates = mlt.transform(&lang, &word.to_lowercase());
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
                let matched_indices = find_matched_token_indices_with_separators(
                    mlt,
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

fn take_value(args: &mut VecDeque<String>, flag: &str) -> String {
    match args.pop_front() {
        Some(v) => v,
        None => {
            eprintln!("Missing value for {flag}");
            process::exit(2);
        }
    }
}

fn main() {
    let mut args: VecDeque<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        print_usage();
        process::exit(2);
    }

    let subcommand = match args.front().map(String::as_str) {
        Some("deinflect") | Some("match") | Some("serve") => args.pop_front().unwrap(),
        _ => "deinflect".to_string(),
    };

    let mut lang = default_lang();
    let mut target: Option<String> = None;
    let mut json_out = false;
    let mut positionals: Vec<String> = Vec::new();

    while let Some(arg) = args.pop_front() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_usage();
                return;
            }
            "-l" | "--lang" => {
                lang = take_value(&mut args, &arg);
            }
            "-t" | "--target" => {
                target = Some(take_value(&mut args, &arg));
            }
            "--json" => {
                json_out = true;
            }
            "--" => {
                positionals.extend(args.drain(..));
            }
            other if other.starts_with('-') => {
                eprintln!("Unknown option: {other}");
                print_usage();
                process::exit(2);
            }
            _ => positionals.push(arg),
        }
    }

    let mlt = MultiLanguageTransformer::extended();

    match subcommand.as_str() {
        "serve" => run_serve(&mlt),
        "match" => {
            let Some(target_word) = target else {
                eprintln!("`match` requires --target <dictionary_form>");
                process::exit(2);
            };
            run_match(&mlt, &lang, &target_word, &positionals, json_out);
        }
        _ => {
            if positionals.is_empty() {
                print_usage();
                process::exit(2);
            }
            run_deinflect(&mlt, &lang, &positionals, json_out);
        }
    }
}
