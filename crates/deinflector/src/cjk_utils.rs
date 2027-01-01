//! Unicode codepoint ranges and predicates for CJK ideographs, punctuation,
//! fullwidth characters, and radicals.

#![allow(dead_code)]

use unicode_normalization::UnicodeNormalization;

use crate::{language_d::TextProcessor, text_processors::BASIC_TEXT_PROCESSOR_OPTIONS}; // Needed for normalize_radicals

/// An inclusive Unicode codepoint range `(min_inclusive, max_inclusive)`.
pub type CodepointRange = (u32, u32);

/// CJK Unified Ideographs block (`U+4E00..=U+9FFF`).
pub const CJK_UNIFIED_IDEOGRAPHS_RANGE: CodepointRange = (0x4e00, 0x9fff);
/// CJK Unified Ideographs Extension A block (`U+3400..=U+4DBF`).
pub const CJK_UNIFIED_IDEOGRAPHS_EXTENSION_A_RANGE: CodepointRange = (0x3400, 0x4dbf);
/// CJK Unified Ideographs Extension B block (`U+20000..=U+2A6DF`).
pub const CJK_UNIFIED_IDEOGRAPHS_EXTENSION_B_RANGE: CodepointRange = (0x20000, 0x2a6df);
/// CJK Unified Ideographs Extension C block (`U+2A700..=U+2B73F`).
pub const CJK_UNIFIED_IDEOGRAPHS_EXTENSION_C_RANGE: CodepointRange = (0x2a700, 0x2b73f);
/// CJK Unified Ideographs Extension D block (`U+2B740..=U+2B81F`).
pub const CJK_UNIFIED_IDEOGRAPHS_EXTENSION_D_RANGE: CodepointRange = (0x2b740, 0x2b81f);
/// CJK Unified Ideographs Extension E block (`U+2B820..=U+2CEAF`).
pub const CJK_UNIFIED_IDEOGRAPHS_EXTENSION_E_RANGE: CodepointRange = (0x2b820, 0x2ceaf);
/// CJK Unified Ideographs Extension F block (`U+2CEB0..=U+2EBEF`).
pub const CJK_UNIFIED_IDEOGRAPHS_EXTENSION_F_RANGE: CodepointRange = (0x2ceb0, 0x2ebef);
/// CJK Unified Ideographs Extension G block (`U+30000..=U+3134F`).
pub const CJK_UNIFIED_IDEOGRAPHS_EXTENSION_G_RANGE: CodepointRange = (0x30000, 0x3134f);
/// CJK Unified Ideographs Extension H block (`U+31350..=U+323AF`).
pub const CJK_UNIFIED_IDEOGRAPHS_EXTENSION_H_RANGE: CodepointRange = (0x31350, 0x323af);
/// CJK Unified Ideographs Extension I block (`U+2EBF0..=U+2EE5F`).
pub const CJK_UNIFIED_IDEOGRAPHS_EXTENSION_I_RANGE: CodepointRange = (0x2ebf0, 0x2ee5f);
/// CJK Compatibility Ideographs block (`U+F900..=U+FAFF`).
pub const CJK_COMPATIBILITY_IDEOGRAPHS_RANGE: CodepointRange = (0xf900, 0xfaff);
/// CJK Compatibility Ideographs Supplement block (`U+2F800..=U+2FA1F`).
pub const CJK_COMPATIBILITY_IDEOGRAPHS_SUPPLEMENT_RANGE: CodepointRange = (0x2f800, 0x2fa1f);

/// All CJK Unified and Compatibility Ideograph codepoint ranges.
pub const CJK_IDEOGRAPH_RANGES: [CodepointRange; 12] = [
    CJK_UNIFIED_IDEOGRAPHS_RANGE,
    CJK_UNIFIED_IDEOGRAPHS_EXTENSION_A_RANGE,
    CJK_UNIFIED_IDEOGRAPHS_EXTENSION_B_RANGE,
    CJK_UNIFIED_IDEOGRAPHS_EXTENSION_C_RANGE,
    CJK_UNIFIED_IDEOGRAPHS_EXTENSION_D_RANGE,
    CJK_UNIFIED_IDEOGRAPHS_EXTENSION_E_RANGE,
    CJK_UNIFIED_IDEOGRAPHS_EXTENSION_F_RANGE,
    CJK_UNIFIED_IDEOGRAPHS_EXTENSION_G_RANGE,
    CJK_UNIFIED_IDEOGRAPHS_EXTENSION_H_RANGE,
    CJK_UNIFIED_IDEOGRAPHS_EXTENSION_I_RANGE,
    CJK_COMPATIBILITY_IDEOGRAPHS_RANGE,
    CJK_COMPATIBILITY_IDEOGRAPHS_SUPPLEMENT_RANGE,
];

/// Fullwidth ASCII/alphanumeric, punctuation, and currency symbol ranges.
pub const FULLWIDTH_CHARACTER_RANGES: [CodepointRange; 8] = [
    (0xff10, 0xff19), // Fullwidth numbers
    (0xff21, 0xff3a), // Fullwidth upper case Latin letters
    (0xff41, 0xff5a), // Fullwidth lower case Latin letters
    (0xff01, 0xff0f), // Fullwidth punctuation 1
    (0xff1a, 0xff1f), // Fullwidth punctuation 2
    (0xff3b, 0xff3f), // Fullwidth punctuation 3
    (0xff5b, 0xff60), // Fullwidth punctuation 4
    (0xffe0, 0xffee), // Currency markers
];

/// CJK Symbols and Punctuation block (`U+3000..=U+303F`).
pub const CJK_PUNCTUATION_RANGE: CodepointRange = (0x3000, 0x303f);

/// CJK Compatibility block (`U+3300..=U+33FF`).
pub const CJK_COMPATIBILITY: CodepointRange = (0x3300, 0x33ff);

/// Kangxi Radicals block (`U+2F00..=U+2FDF`).
pub const KANGXI_RADICALS_RANGE: CodepointRange = (0x2f00, 0x2fdf);
/// CJK Radicals Supplement block (`U+2E80..=U+2EFF`).
pub const CJK_RADICALS_SUPPLEMENT_RANGE: CodepointRange = (0x2e80, 0x2eff);
/// CJK Strokes block (`U+31C0..=U+31EF`).
pub const CJK_STROKES_RANGE: CodepointRange = (0x31c0, 0x31ef);

/// All CJK radical and stroke codepoint ranges.
pub const CJK_RADICALS_RANGES: [CodepointRange; 3] = [
    KANGXI_RADICALS_RANGE,
    CJK_RADICALS_SUPPLEMENT_RANGE,
    CJK_STROKES_RANGE,
];

/// Returns `true` if `code_point` falls within the inclusive `range`.
pub fn is_code_point_in_range(code_point: u32, range: CodepointRange) -> bool {
    // FIX: Ensured it uses <= max
    code_point >= range.0 && code_point <= range.1
}

/// Returns `true` if `code_point` falls within any of the inclusive `ranges`.
pub fn is_code_point_in_ranges(code_point: u32, ranges: &[CodepointRange]) -> bool {
    for &(min, max) in ranges {
        if code_point >= min && code_point <= max {
            return true;
        }
    }
    false
}

