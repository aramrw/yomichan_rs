use std::path::PathBuf;

use anyhow::{bail, Context};
use clap::Subcommand;
use serde::Serialize;
use yomichan_rs::Yomichan;

#[derive(Subcommand, Debug)]
pub enum DictCommand {
    /// Import one or more Yomitan .zip files or directories containing .zip files
    Import {
        /// Paths to dictionary .zip files or directories
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        /// Optional ISO-639 language code to set and save (e.g. de, ja, es)
        #[arg(long)]
        lang: Option<String>,
    },
    /// List installed dictionaries and active language
    List,
    /// Remove one or more dictionaries by title
    Remove {
        /// Exact dictionary titles to remove
        #[arg(required = true)]
        names: Vec<String>,
    },
    /// Get or set the active profile language
    Lang {
        /// ISO-639 language code to set and save
        iso: Option<String>,
    },
    /// Configure lookup settings (POS filter, search resolution, sort frequency dictionary)
    Configure {
        /// Enable or disable part-of-speech filtering across all dictionaries
        #[arg(long)]
        pos_filter: Option<bool>,
        /// Text search resolution: "word" (spaced languages) or "letter" (CJK)
        #[arg(long)]
        resolution: Option<String>,
        /// Preferred frequency dictionary title for sorting search results (empty string clears)
        #[arg(long)]
        sort_freq: Option<String>,
        /// Frequency sorting mode: "rank" / "ascending" or "occurrence" / "descending"
        #[arg(long)]
        sort_freq_order: Option<String>,
    },
}

#[derive(Serialize)]
struct DictInfoJson {
    title: String,
    revision: String,
    terms: u16,
    term_meta_freq: u32,
    term_meta_pitch: u32,
    term_meta_ipa: u32,
    kanji: u16,
    enabled: bool,
    main_dictionary: bool,
}

#[derive(Serialize)]
struct DictListJson {
    db_path: String,
    language: String,
    main_dictionary: String,
    dictionaries: Vec<DictInfoJson>,
}

fn expand_zip_paths(inputs: &[PathBuf]) -> anyhow::Result<Vec<PathBuf>> {
    let mut zips = Vec::new();
    for path in inputs {
        if !path.exists() {
            bail!("Path does not exist: {}", path.display());
        }
        if path.is_dir() {
            let mut dir_zips = Vec::new();
            for entry in std::fs::read_dir(path)
                .with_context(|| format!("Failed to read directory {}", path.display()))?
            {
                let entry = entry?;
                let p = entry.path();
                if p.is_file()
                    && p.extension()
                        .and_then(|s| s.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
                {
                    dir_zips.push(p);
                }
            }
            dir_zips.sort();
            zips.extend(dir_zips);
        } else {
            zips.push(path.clone());
        }
    }
    if zips.is_empty() {
        bail!("No dictionary .zip files found in the provided paths");
    }
    Ok(zips)
}

pub fn run(ycd: &Yomichan, command: DictCommand, json_output: bool) -> anyhow::Result<()> {
    match command {
        DictCommand::Import { paths, lang } => {
            let zip_paths = expand_zip_paths(&paths)?;
            ycd.import_dictionaries(&zip_paths)?;
            if let Some(iso) = &lang {
                ycd.set_language(iso)?;
                ycd.save_settings()?;
            }
            if json_output {
                let imported_files: Vec<String> = zip_paths
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect();
                let payload = serde_json::json!({
                    "imported_files": imported_files,
                    "language": ycd.language()?,
                    "dictionaries": ycd.dictionary_summaries()?.into_iter().map(|s| s.title).collect::<Vec<_>>(),
                });
                println!("{}", serde_json::to_string_pretty(&payload)?);
            } else {
                println!(
                    "Imported {} dictionary archive(s) into {} (language: {})",
                    zip_paths.len(),
                    ycd.db_path().display(),
                    ycd.language()?
                );
            }
        }
        DictCommand::List => {
            let summaries = ycd.dictionary_summaries()?;
            let (language, main_dict, profile_dicts) = ycd.with_profile(|p| {
                (
                    p.options().general.language.clone(),
                    p.main_dictionary().to_string(),
                    p.dictionaries()
                        .iter()
                        .map(|(k, v)| (k.clone(), v.enabled))
                        .collect::<std::collections::HashMap<_, _>>(),
                )
            })?;

            if json_output {
                let dictionaries = summaries
                    .into_iter()
                    .map(|s| {
                        let enabled = profile_dicts.get(&s.title).copied().unwrap_or(true);
                        let is_main = s.title == main_dict;
                        DictInfoJson {
                            title: s.title,
                            revision: s.revision,
                            terms: s.counts.terms.total,
                            term_meta_freq: s.counts.term_meta.meta.freq,
                            term_meta_pitch: s.counts.term_meta.meta.pitch,
                            term_meta_ipa: s.counts.term_meta.meta.ipa,
                            kanji: s.counts.kanji.total,
                            enabled,
                            main_dictionary: is_main,
                        }
                    })
                    .collect();
                let payload = DictListJson {
                    db_path: ycd.db_path().display().to_string(),
                    language,
                    main_dictionary: main_dict,
                    dictionaries,
                };
                println!("{}", serde_json::to_string_pretty(&payload)?);
            } else {
                println!("Database: {}", ycd.db_path().display());
                println!(
                    "Language: {}",
                    if language.is_empty() { "<unset>" } else { &language }
                );
                println!(
                    "Main dictionary: {}",
                    if main_dict.is_empty() { "<unset>" } else { &main_dict }
                );
                if summaries.is_empty() {
                    println!("No dictionaries installed.");
                } else {
                    for s in summaries {
                        let enabled = profile_dicts.get(&s.title).copied().unwrap_or(true);
                        println!(
                            "- {} (rev {}, terms: {}, freq: {}, enabled: {})",
                            s.title,
                            s.revision,
                            s.counts.terms.total,
                            s.counts.term_meta.meta.freq,
                            enabled
                        );
                    }
                }
            }
        }
        DictCommand::Remove { names } => {
            for name in &names {
                ycd.remove_dictionary(name)?;
            }
            if json_output {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({ "removed": names }))?
                );
            } else {
                println!("Removed {} dictionary(ies).", names.len());
            }
        }
        DictCommand::Lang { iso } => {
            if let Some(new_lang) = iso {
                ycd.set_language(&new_lang)?;
                ycd.save_settings()?;
            }
            let current = ycd.language()?;
            if json_output {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({ "language": current }))?
                );
            } else {
                println!("{}", current);
            }
        }
        DictCommand::Configure {
            pos_filter,
            resolution,
            sort_freq,
            sort_freq_order,
        } => {
            if let Some(enabled) = pos_filter {
                ycd.set_parts_of_speech_filter(enabled)?;
            }
            if let Some(res) = &resolution {
                let parsed = match res.trim().to_ascii_lowercase().as_str() {
                    "word" => yomichan_rs::settings::core::SearchResolution::Word,
                    "letter" => yomichan_rs::settings::core::SearchResolution::Letter,
                    other => bail!("Invalid --resolution '{other}': expected 'word' or 'letter'"),
                };
                ycd.set_search_resolution(parsed)?;
            }
            if let Some(dict) = sort_freq {
                let opt = if dict.trim().is_empty() {
                    None
                } else {
                    Some(dict)
                };
                ycd.set_sort_frequency_dictionary(opt)?;
            }
            if let Some(order) = &sort_freq_order {
                let parsed = match order.trim().to_ascii_lowercase().as_str() {
                    "rank" | "ascending" => {
                        yomichan_rs::translator::types::FindTermsSortOrder::Ascending
                    }
                    "occurrence" | "descending" => {
                        yomichan_rs::translator::types::FindTermsSortOrder::Descending
                    }
                    other => bail!(
                        "Invalid --sort-freq-order '{other}': expected 'rank', 'ascending', 'occurrence', or 'descending'"
                    ),
                };
                ycd.set_sort_frequency_dictionary_order(parsed)?;
            }
            ycd.save_settings()?;
            if json_output {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "db_path": ycd.db_path().display().to_string(),
                        "language": ycd.language()?,
                        "pos_filter": pos_filter,
                        "resolution": resolution,
                        "sort_freq_order": sort_freq_order,
                    }))?
                );
            } else {
                println!("Updated dictionary settings in {}", ycd.db_path().display());
            }
        }
    }
    Ok(())
}
