/// Maps an HTTP `Content-Type` header value to a canonical file extension (including leading `.`),
/// matching Yomitan's `getFileExtensionFromAudioMediaType` in `media-util.js`.
pub fn extension_from_content_type(content_type: &str) -> Option<&'static str> {
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    match mime.as_str() {
        "audio/aac" => Some(".aac"),
        "audio/mpeg" | "audio/mp3" => Some(".mp3"),
        "audio/mp4" => Some(".mp4"),
        "audio/ogg" | "audio/vorbis" | "application/ogg" => Some(".ogg"),
        "audio/vnd.wav" | "audio/wave" | "audio/wav" | "audio/x-wav" | "audio/x-pn-wav" => {
            Some(".wav")
        }
        "audio/flac" => Some(".flac"),
        "audio/webm" => Some(".webm"),
        _ => None,
    }
}

/// Returns the mapped extension for `content_type`, falling back to `".mp3"` like Yomitan.
pub fn extension_or_default(content_type: Option<&str>) -> &'static str {
    content_type
        .and_then(extension_from_content_type)
        .unwrap_or(".mp3")
}

/// Sanitizes a filename for Anki media tags (removes `]` and path separators).
pub fn sanitize_anki_filename(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|&c| c != ']' && c != '/' && c != '\\' && c != '\0')
        .collect()
}
