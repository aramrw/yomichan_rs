use std::collections::HashSet;
use std::path::PathBuf;

use anyhow::{bail, Context};
use clap::Subcommand;
use yomichan_rs::anki::{DefinitionFormat, DisplayAnki, MediaInput, NoteBuildOptions};
use yomichan_rs::settings::core::AnkiTermFieldType;
use yomichan_rs::Yomichan;

use super::lookup::DefinitionFormatArg;

#[derive(Subcommand, Debug)]
pub enum AnkiCommand {
    /// Sync decks and note models from AnkiConnect and save to the database
    Sync,
    /// List available Anki decks
    Decks {
        /// Refresh maps from AnkiConnect before listing
        #[arg(long)]
        sync: bool,
    },
    /// List available Anki note models
    Models {
        /// Refresh maps from AnkiConnect before listing
        #[arg(long)]
        sync: bool,
    },
    /// List field names for a specific Anki note model
    Fields {
        /// Name of the Anki note model
        model: String,
        /// Refresh maps from AnkiConnect before listing
        #[arg(long)]
        sync: bool,
    },
    /// Configure deck, model, field mappings, and optional tags on the active profile
    Configure {
        /// Target Anki deck name
        #[arg(long)]
        deck: String,
        /// Target Anki note model name
        #[arg(long)]
        model: String,
        /// Repeatable mapping of <type>=<field_name> (term, reading, sentence, definition, frequency, term-audio, sentence-audio, image)
        #[arg(long = "map", value_name = "TYPE=FIELD", required = true)]
        maps: Vec<String>,
        /// Comma-separated default tags to apply to built notes
        #[arg(long)]
        tags: Option<String>,
        /// Use cached Anki maps without syncing from AnkiConnect first
        #[arg(long)]
        no_sync: bool,
    },
    /// Query existing Anki notes and list non-empty values for a field
    Known {
        /// Anki search query (e.g. "deck:deutch")
        #[arg(long)]
        query: String,
        /// Field name to extract (e.g. "wordDictionaryForm")
        #[arg(long)]
        field: String,
        /// Optional output file path (writes JSON array if --json, else one value per line)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Build an Anki Note in memory from a lookup (saving to JSON and/or pushing to Anki)
    Build {
        /// Text or word to look up
        text: String,
        /// Temporarily override profile language for this lookup
        #[arg(long)]
        lang: Option<String>,
        /// Segment index to use (defaults to first matched segment)
        #[arg(long)]
        segment: Option<usize>,
        /// Entry index within the selected segment
        #[arg(long, default_value_t = 0)]
        entry: usize,
        /// Context sentence to attach to the note
        #[arg(long)]
        sentence: Option<String>,
        /// Wrap the first matching occurrence of this substring in <span class="highlight">...</span> inside --sentence
        #[arg(long)]
        highlight: Option<String>,
        /// Format for definition and frequency fields
        #[arg(long, value_enum, default_value_t = DefinitionFormatArg::Html)]
        format: DefinitionFormatArg,
        /// Path to term audio file
        #[arg(long)]
        term_audio: Option<PathBuf>,
        /// Path to sentence audio file
        #[arg(long)]
        sentence_audio: Option<PathBuf>,
        /// Path to image/screenshot file
        #[arg(long)]
        image: Option<PathBuf>,
        /// Comma-separated extra tags to attach to this note
        #[arg(long)]
        tags: Option<String>,
        /// Override target deck name
        #[arg(long)]
        deck: Option<String>,
        /// Override target model name
        #[arg(long)]
        model: Option<String>,
        /// Save built note(s) to a JSON file
        #[arg(long)]
        out: Option<PathBuf>,
        /// Append to --out if the file already exists
        #[arg(long)]
        append: bool,
        /// Immediately push the built note to AnkiConnect
        #[arg(long)]
        push: bool,
        /// Allow creating a new note even if the first field already exists in Anki
        #[arg(long, default_value_t = false)]
        allow_duplicates: bool,
        /// Print a summary of the built note fields
        #[arg(long, default_value_t = false)]
        details: bool,
    },
    /// Push previously saved Note JSON array to AnkiConnect
    Push {
        /// Path to JSON file containing serialized Note array
        file: PathBuf,
        /// Allow creating new notes even if duplicates already exist in Anki
        #[arg(long, default_value_t = false)]
        allow_duplicates: bool,
        /// Print each note being pushed and its resulting Anki ID
        #[arg(long, default_value_t = false)]
        details: bool,
    },
}

fn parse_field_mapping(spec: &str) -> anyhow::Result<AnkiTermFieldType> {
    let (kind, field) = spec
        .split_once('=')
        .with_context(|| format!("Invalid --map '{spec}': expected TYPE=FIELD"))?;
    let kind = kind.trim().to_ascii_lowercase();
    let field = field.trim();
    if field.is_empty() {
        bail!("Invalid --map '{spec}': field name cannot be empty");
    }
    let mapping = match kind.as_str() {
        "term" => AnkiTermFieldType::Term(field.to_string()),
        "reading" => AnkiTermFieldType::Reading(field.to_string()),
        "sentence" => AnkiTermFieldType::Sentence(field.to_string()),
        "definition" | "def" => AnkiTermFieldType::Definition(field.to_string()),
        "frequency" | "freq" => AnkiTermFieldType::Frequency(field.to_string()),
        "deinflections" | "deinflection" | "inflections" | "inflection" => {
            AnkiTermFieldType::Deinflections(field.to_string())
        }
        "term-audio" | "termaudio" | "term_audio" => {
            AnkiTermFieldType::TermAudio(field.to_string())
        }
        "sentence-audio" | "sentenceaudio" | "sentence_audio" => {
            AnkiTermFieldType::SentenceAudio(field.to_string())
        }
        "image" | "picture" => AnkiTermFieldType::Image(field.to_string()),
        _ => bail!(
            "Unknown field mapping type '{kind}'. Expected one of: term, reading, sentence, definition, frequency, deinflections, term-audio, sentence-audio, image"
        ),
    };
    Ok(mapping)
}

fn parse_csv_tags(raw: Option<String>) -> Vec<String> {
    raw.map(|s| {
        s.split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(ToOwned::to_owned)
            .collect()
    })
    .unwrap_or_default()
}

fn highlight_substring(sentence: &str, needle: &str) -> String {
    if needle.is_empty() {
        return sentence.to_string();
    }
    if let Some(pos) = sentence.find(needle) {
        let end = pos + needle.len();
        return format!(
            "{}<span class=\"highlight\">{}</span>{}",
            &sentence[..pos],
            &sentence[pos..end],
            &sentence[end..]
        );
    }
    let lower_sentence = sentence.to_lowercase();
    let lower_needle = needle.to_lowercase();
    if let Some(pos) = lower_sentence.find(&lower_needle) {
        let end = pos + lower_needle.len();
        if sentence.is_char_boundary(pos) && sentence.is_char_boundary(end) {
            return format!(
                "{}<span class=\"highlight\">{}</span>{}",
                &sentence[..pos],
                &sentence[pos..end],
                &sentence[end..]
            );
        }
    }
    sentence.to_string()
}

fn ensure_synced(ycd: &Yomichan, force: bool) -> anyhow::Result<()> {
    let is_empty = {
        let opts_ptr = ycd.options();
        let opts = opts_ptr.read();
        let anki = opts.anki().read();
        anki.note_models_map().is_empty() || anki.decks_map().is_empty()
    };
    if force || is_empty {
        ycd.anki().update_all_anki_maps()?;
        ycd.save_settings()?;
    }
    Ok(())
}

pub fn run(ycd: &Yomichan, command: AnkiCommand, json_output: bool) -> anyhow::Result<()> {
    let anki = ycd.anki();
    match command {
        AnkiCommand::Sync => {
            anki.update_all_anki_maps()?;
            ycd.save_settings()?;
            let decks = anki.deck_names();
            let models = anki.model_names();
            if json_output {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "decks": decks,
                        "models": models,
                    }))?
                );
            } else {
                println!(
                    "Synced {} deck(s) and {} model(s) into {}",
                    decks.len(),
                    models.len(),
                    ycd.db_path().display()
                );
            }
        }
        AnkiCommand::Decks { sync } => {
            ensure_synced(ycd, sync)?;
            let decks = anki.deck_names();
            if json_output {
                println!("{}", serde_json::to_string_pretty(&decks)?);
            } else {
                for deck in decks {
                    println!("{deck}");
                }
            }
        }
        AnkiCommand::Models { sync } => {
            ensure_synced(ycd, sync)?;
            let models = anki.model_names();
            if json_output {
                println!("{}", serde_json::to_string_pretty(&models)?);
            } else {
                for model in models {
                    println!("{model}");
                }
            }
        }
        AnkiCommand::Fields { model, sync } => {
            ensure_synced(ycd, sync)?;
            let fields = {
                let opts_ptr = ycd.options();
                let opts = opts_ptr.read();
                let global_anki = opts.anki().read();
                let (_, _, details) = global_anki.find_model_by_name(&model)?;
                details.fields.clone()
            };
            if json_output {
                println!("{}", serde_json::to_string_pretty(&fields)?);
            } else {
                for (i, field) in fields.iter().enumerate() {
                    println!("{i}: {field}");
                }
            }
        }
        AnkiCommand::Configure {
            deck,
            model,
            maps,
            tags,
            no_sync,
        } => {
            let parsed_maps: Vec<AnkiTermFieldType> = maps
                .iter()
                .map(|m| parse_field_mapping(m))
                .collect::<anyhow::Result<_>>()?;
            anki.configure_note_creation_by_names(&model, &deck, &parsed_maps, !no_sync)?;
            if let Some(raw_tags) = tags {
                anki.set_tags(parse_csv_tags(Some(raw_tags)))?;
            }
            ycd.save_settings()?;

            if json_output {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "deck": deck,
                        "model": model,
                        "mappings": parsed_maps,
                        "tags": anki.tags()?,
                    }))?
                );
            } else {
                println!("Configured Anki mapping for deck '{deck}' and model '{model}'.");
            }
        }
        AnkiCommand::Known { query, field, out } => {
            let values = anki.find_field_values(&query, &field)?;
            let mut seen = HashSet::new();
            let unique: Vec<String> = values
                .into_iter()
                .filter(|v| seen.insert(v.clone()))
                .collect();

            if let Some(out_path) = out {
                let content = if json_output {
                    serde_json::to_string_pretty(&unique)?
                } else {
                    unique.join("\n")
                };
                std::fs::write(&out_path, content)
                    .with_context(|| format!("Failed to write {}", out_path.display()))?;
                if json_output {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "count": unique.len(),
                            "out": out_path.display().to_string(),
                        }))?
                    );
                } else {
                    println!("Wrote {} unique values to {}", unique.len(), out_path.display());
                }
            } else if json_output {
                println!("{}", serde_json::to_string_pretty(&unique)?);
            } else {
                for v in unique {
                    println!("{v}");
                }
            }
        }
        AnkiCommand::Build {
            text,
            lang,
            segment,
            entry,
            sentence,
            highlight,
            format,
            term_audio,
            sentence_audio,
            image,
            tags,
            deck,
            model,
            out,
            append,
            push,
            allow_duplicates,
            details,
        } => {
            if let Some(iso) = &lang {
                ycd.set_language(iso)?;
            }
            let search_res = ycd.search(&text)?;
            let selected_seg = match segment {
                Some(idx) => search_res
                    .segments
                    .get(idx)
                    .with_context(|| format!("Segment index {idx} out of bounds"))?,
                None => search_res
                    .segments
                    .iter()
                    .find(|s| !s.entries.is_empty())
                    .context("No dictionary entries matched input text")?,
            };
            let selected_entry = selected_seg.entries.get(entry).with_context(|| {
                format!(
                    "Entry index {entry} out of bounds for segment '{}'",
                    selected_seg.text
                )
            })?;

            let formatted_sentence = sentence.map(|s| match &highlight {
                Some(needle) => highlight_substring(&s, needle),
                None => s,
            });
            let definition_format: DefinitionFormat = format.into();
            let build_opts = NoteBuildOptions {
                sentence: formatted_sentence,
                definition_format,
                term_audio: term_audio.map(MediaInput::Path),
                sentence_audio: sentence_audio.map(MediaInput::Path),
                image: image.map(MediaInput::Path),
                extra_tags: parse_csv_tags(tags),
                deck_override: deck,
                model_override: model,
                allow_duplicates,
                ..Default::default()
            };

            let note = anki.build_note(selected_entry, &build_opts)?;

            if let Some(out_path) = &out {
                let mut notes = if append && out_path.exists() {
                    DisplayAnki::load_notes(out_path)?
                } else {
                    Vec::new()
                };
                notes.push(note.clone());
                DisplayAnki::save_notes(out_path, &notes)?;
            }

            let pushed_ids = if push {
                Some(anki.add_notes_with_options(std::slice::from_ref(&note), allow_duplicates)?)
            } else {
                None
            };

            if json_output || (out.is_none() && !push) {
                if let Some(ids) = &pushed_ids {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "note": note,
                            "pushed_ids": ids,
                            "out": out.as_ref().map(|p| p.display().to_string()),
                        }))?
                    );
                } else if let Some(out_path) = &out {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "note": note,
                            "out": out_path.display().to_string(),
                        }))?
                    );
                } else {
                    println!("{}", serde_json::to_string_pretty(&note)?);
                }
            } else {
                if details {
                    let first_val = note
                        .fields()
                        .values()
                        .next()
                        .map(|s| s.as_str())
                        .unwrap_or("");
                    println!(
                        "'{}' (from '{}') -> {}/{} [audio: {}, image: {}]",
                        first_val,
                        selected_seg.text,
                        note.deck_name(),
                        note.model_name(),
                        if note.has_audio() { "yes" } else { "no" },
                        if note.has_picture() { "yes" } else { "no" }
                    );
                }
                if let Some(out_path) = &out {
                    println!("Saved note to {}", out_path.display());
                }
                if let Some(ids) = &pushed_ids {
                    println!("Pushed to Anki: {:?}", ids);
                }
            }
        }
        AnkiCommand::Push {
            file,
            allow_duplicates,
            details,
        } => {
            let notes = DisplayAnki::load_notes(&file)?;
            let ids = anki.add_notes_with_options(&notes, allow_duplicates)?;
            let added = ids.iter().filter(|id| id.is_some()).count();
            let skipped = ids.len() - added;
            if json_output {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "total": ids.len(),
                        "added": added,
                        "skipped": skipped,
                        "ids": ids,
                    }))?
                );
            } else {
                if details {
                    for (i, (note, id)) in notes.iter().zip(ids.iter()).enumerate() {
                        let first_val = note
                            .fields()
                            .values()
                            .next()
                            .map(|s| s.as_str())
                            .unwrap_or("");
                        let status = match id {
                            Some(nid) => format!("id={nid}"),
                            None => "skipped/duplicate".to_string(),
                        };
                        println!(
                            "[{}/{}] '{}' -> {}/{} ({})",
                            i + 1,
                            notes.len(),
                            first_val,
                            note.deck_name(),
                            note.model_name(),
                            status
                        );
                    }
                }
                println!(
                    "Processed {} note(s): {} added, {} skipped/duplicate.",
                    ids.len(),
                    added,
                    skipped
                );
            }
        }
    }
    Ok(())
}
