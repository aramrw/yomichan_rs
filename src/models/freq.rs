use serde::{Deserialize, Serialize};

/// Normalized frequency entry returned by [`crate::Yomichan::get_frequencies`].
///
/// Retains the original dictionary name and raw `rank` alongside a log-normalized
/// `normalized` score in `0.0..=1.0` (`1.0` = most frequent / rank 1, `0.0` = rarest).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrequencyInfo {
    pub dictionary: String,
    pub rank: u32,
    pub display_value: Option<String>,
    pub normalized: f32,
}

/// Converts a positive frequency `rank` within a dictionary of size `max_rank` into a
/// Zipf-friendly log-normalized score in `0.0..=1.0` (`1.0` = rank 1, `0.0` = rank >= max_rank).
pub fn normalize_frequency_rank(rank: u32, max_rank: u32) -> f32 {
    let denom = (max_rank.max(2) as f32).ln();
    let numer = (rank.max(1) as f32).ln();
    (1.0 - (numer / denom)).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_frequency_rank_monotonic() {
        let top = normalize_frequency_rank(1, 50_000);
        let mid = normalize_frequency_rank(1_000, 50_000);
        let rare = normalize_frequency_rank(50_000, 50_000);
        assert!((top - 1.0).abs() < 1e-6);
        assert!(top > mid && mid > rare);
        assert!((rare - 0.0).abs() < 1e-6);
    }
}
