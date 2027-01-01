use thiserror::Error;

/// Errors that can occur when resolving or downloading term audio.
#[derive(Error, Debug)]
pub enum AudioError {
    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("HTTP request to '{url}' returned non-success status {status}")]
    HttpStatus { url: String, status: u16 },
    #[error("Invalid audio URL '{url}': {source}")]
    InvalidUrl {
        url: String,
        #[source]
        source: url::ParseError,
    },
    #[error("Invalid custom-json response from '{url}': {message}")]
    InvalidCustomJson { url: String, message: String },
    #[error("Unsupported language for LanguagePod101: '{0}'")]
    UnsupportedLanguage(String),
    #[error("Audio response from '{url}' was empty")]
    EmptyAudio { url: String },
    #[error("Could not download audio from any configured source: {errors:?}")]
    NoAudioFound { errors: Vec<String> },
}

pub type AudioResult<T> = Result<T, AudioError>;
