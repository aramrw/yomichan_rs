mod commands;

use std::path::PathBuf;

use clap::{ArgAction, Parser, Subcommand};
use tracing_subscriber::EnvFilter;
use yomichan_rs::Yomichan;

use commands::{
    anki::AnkiCommand, deinflect::DeinflectArgs, dict::DictCommand, lookup::LookupArgs,
};

#[derive(Parser, Debug)]
#[command(
    name = "yomichanrs-cli",
    version,
    about = "CLI for yomichan_rs: dictionary management, text lookup, and Anki note generation"
)]
pub struct Cli {
    /// Path to a .ycd database file or directory (optional for `deinflect`)
    #[arg(long, global = true, env = "YOMICHAN_DB")]
    pub db: Option<PathBuf>,

    /// Emit machine-readable JSON on stdout
    #[arg(long, global = true, default_value_t = false)]
    pub json: bool,

    /// AnkiConnect port override
    #[arg(long, global = true, env = "ANKI_CONNECT_PORT")]
    pub anki_port: Option<String>,

    /// Increase log verbosity (-v info, -vv debug) on stderr
    #[arg(short, long, global = true, action = ArgAction::Count)]
    pub verbose: u8,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Manage Yomitan dictionaries and profile language in the database
    Dict {
        #[command(subcommand)]
        command: DictCommand,
    },
    /// Scan and look up words in text
    Lookup(LookupArgs),
    /// Inspect Anki, configure mappings, query known terms, and build/push notes
    Anki {
        #[command(subcommand)]
        command: AnkiCommand,
    },
    /// Deinflect words, match sentence tokens, or run the Anki highlighter NDJSON server
    Deinflect(DeinflectArgs),
}

fn init_tracing(verbose: u8) {
    let default_level = match verbose {
        0 => "warn",
        1 => "info",
        _ => "debug",
    };
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(default_level));

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    init_tracing(cli.verbose);

    if let Command::Deinflect(args) = cli.command {
        return commands::deinflect::run(args, cli.db.as_deref(), cli.json);
    }

    let db_path = cli.db.unwrap_or_else(|| PathBuf::from("db.ycd"));
    let ycd = Yomichan::new(&db_path)?;
    if let Some(port) = &cli.anki_port {
        ycd.anki().set_port(port);
    }

    match cli.command {
        Command::Dict { command } => commands::dict::run(&ycd, command, cli.json),
        Command::Lookup(args) => commands::lookup::run(&ycd, args, cli.json),
        Command::Anki { command } => commands::anki::run(&ycd, command, cli.json),
        Command::Deinflect(_) => unreachable!(),
    }
}
