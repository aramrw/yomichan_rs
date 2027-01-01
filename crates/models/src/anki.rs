use serde::{Deserialize, Serialize};

/// Summary of an existing Anki note matched by term search.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnkiNoteMatch {
    pub note_id: i64,
    pub term: String,
    #[serde(default)]
    pub sentence_preview: Option<String>,
}
