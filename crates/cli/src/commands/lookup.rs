use clap::{Args, ValueEnum};
use serde::Serialize;
use yomichan_rs::anki::{format_definitions, format_frequencies, DefinitionFormat};
use yomichan_rs::models::dictionary::TermFrequency;
use yomichan_rs::Yomichan;

#[derive(Clone, Copy, Debug, Default, ValueEnum)]
pub enum DefinitionFormatArg {
    #[default]
    Html,
    Plain,
}

impl From<DefinitionFormatArg> for DefinitionFormat {
    fn from(value: DefinitionFormatArg) -> Self {
        match value {
            DefinitionFormatArg::Html => DefinitionFormat::Html,
            DefinitionFormatArg::Plain => DefinitionFormat::PlainText,
        }
    }
}

#[derive(Args, Debug)]
pub struct LookupArgs {
    /// Text or sentence to scan and look up
    pub text: String,

    /// Temporarily override profile language for this lookup
    #[arg(long)]
    pub lang: Option<String>,

    /// Format for rendered definitions and frequencies
    #[arg(long, value_enum, default_value_t = DefinitionFormatArg::Plain)]
    pub format: DefinitionFormatArg,
}

#[derive(Serialize)]
struct LookupHeadwordJson {
    term: String,
    reading: String,
    word_classes: Vec<String>,
}

#[derive(Serialize)]
struct LookupEntryJson {
    headwords: Vec<LookupHeadwordJson>,
    definition: String,
    frequency: String,
    frequencies: Vec<TermFrequency>,
    score: i64,
}

#[derive(Serialize)]
struct LookupSegmentJson {
    text: String,
    entries: Vec<LookupEntryJson>,
}

#[derive(Serialize)]
struct LookupResultJson {
    original_text: String,
    language: String,
    segments: Vec<LookupSegmentJson>,
}

pub fn run(ycd: &Yomichan, args: LookupArgs, json_output: bool) -> anyhow::Result<()> {
    if let Some(lang) = &args.lang {
        ycd.set_language(lang)?;
    }

    let format: DefinitionFormat = args.format.into();
    let result = ycd.search(&args.text)?;
    let language = ycd.language()?;

    if json_output {
        let segments = result
            .segments
            .iter()
            .map(|seg| LookupSegmentJson {
                text: seg.text.clone(),
                entries: seg
                    .entries
                    .iter()
                    .map(|entry| LookupEntryJson {
                        headwords: entry
                            .headwords
                            .iter()
                            .map(|hw| LookupHeadwordJson {
                                term: hw.term.clone(),
                                reading: hw.reading.clone(),
                                word_classes: hw.word_classes.clone(),
                            })
                            .collect(),
                        definition: format_definitions(entry, format),
                        frequency: format_frequencies(entry, format),
                        frequencies: entry.frequencies.clone(),
                        score: entry.score,
                    })
                    .collect(),
            })
            .collect();

        let payload = LookupResultJson {
            original_text: result.original_text,
            language,
            segments,
        };
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }

    let mut matched_any = false;
    for seg in &result.segments {
        if seg.entries.is_empty() {
            continue;
        }
        matched_any = true;
        println!("=== {} ===", seg.text);
        for (idx, entry) in seg.entries.iter().enumerate() {
            let headword = entry
                .headwords
                .iter()
                .map(|hw| {
                    if hw.reading.is_empty() || hw.reading == hw.term {
                        hw.term.clone()
                    } else {
                        format!("{} ({})", hw.term, hw.reading)
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            println!("[{idx}] {headword}");
            let freq = format_frequencies(entry, format);
            if !freq.is_empty() {
                println!("  freq: {freq}");
            }
            let def = format_definitions(entry, format);
            if !def.is_empty() {
                for line in def.lines() {
                    println!("  {line}");
                }
            }
        }
    }
    if !matched_any {
        println!("No dictionary entries matched.");
    }
    Ok(())
}
