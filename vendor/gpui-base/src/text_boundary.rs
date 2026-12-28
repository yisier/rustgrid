use std::ops::Range;

use unicode_bidi::{BidiClass, bidi_class};

#[derive(Clone, Copy)]
enum CharacterKind {
    Word,
    Whitespace,
    Newline,
    Other,
}

impl From<char> for CharacterKind {
    fn from(character: char) -> Self {
        if is_word_character(character) {
            Self::Word
        } else if matches!(character, '\n' | '\r') {
            Self::Newline
        } else if character.is_whitespace() {
            Self::Whitespace
        } else {
            Self::Other
        }
    }
}

/// Scripts are listed one by one rather than taken from `char::is_alphanumeric`.
/// Spacing scripts break words at spaces and punctuation; CJK text has no spaces, so a
/// contiguous run of ideographs/kana/hangul is one word (double-clicking a Chinese phrase
/// selects the whole phrase instead of a single character).
pub(crate) fn is_word_character(character: char) -> bool {
    character == '_'
        || character.is_ascii_alphanumeric()
        || matches!(character, '\u{00C0}'..='\u{024F}' | '\u{0400}'..='\u{04FF}' | '\u{1E00}'..='\u{1EFF}' | '\u{0300}'..='\u{036F}')
        || is_hebrew_or_arabic_word_character(character)
        || is_cjk_word_character(character)
}

/// Letters, digits and combining marks of Han, kana, hangul and bopomofo. A run of these with
/// no spaces or punctuation is one word, matching how editors treat double-click selection in
/// Chinese/Japanese/Korean text. Full-width punctuation and symbols (e.g. `，`, `。`) are not
/// alphanumeric and still break the run.
fn is_cjk_word_character(character: char) -> bool {
    matches!(
        character,
        '\u{1100}'..='\u{11FF}' // Hangul Jamo
            | '\u{302A}'..='\u{302F}' // Bopomofo tone marks
            | '\u{3040}'..='\u{30FF}' // Hiragana, Katakana (incl. voiced sound marks)
            | '\u{3100}'..='\u{312F}' // Bopomofo
            | '\u{3130}'..='\u{318F}' // Hangul Compatibility Jamo
            | '\u{31A0}'..='\u{31BF}' // Bopomofo Extended
            | '\u{31F0}'..='\u{31FF}' // Katakana Phonetic Extensions
            | '\u{3400}'..='\u{4DBF}' // CJK Unified Ideographs Extension A
            | '\u{4E00}'..='\u{9FFF}' // CJK Unified Ideographs
            | '\u{A960}'..='\u{A97F}' // Hangul Jamo Extended-A
            | '\u{AC00}'..='\u{D7AF}' // Hangul Syllables
            | '\u{D7B0}'..='\u{D7FF}' // Hangul Jamo Extended-B
            | '\u{F900}'..='\u{FAFF}' // CJK Compatibility Ideographs
            | '\u{FF66}'..='\u{FFDC}' // Halfwidth Katakana and Hangul
            | '\u{1B000}'..='\u{1B16F}' // Kana Supplement / Extended-A
            | '\u{20000}'..='\u{2FA1F}' // CJK Extensions B-F, Compatibility Supplement
            | '\u{30000}'..='\u{323AF}' // CJK Extensions G-H
    ) && (character.is_alphanumeric()
        || matches!(character, '\u{302A}'..='\u{302F}' | '\u{3099}'..='\u{309A}'))
}

/// Letters, digits and combining marks (niqqud, harakat) of the Hebrew and Arabic
/// blocks. Their punctuation and symbols, such as `،` and `؟`, still break words.
fn is_hebrew_or_arabic_word_character(character: char) -> bool {
    matches!(
        character,
        '\u{0590}'..='\u{05FF}' // Hebrew
            | '\u{0600}'..='\u{06FF}' // Arabic
            | '\u{0750}'..='\u{077F}' // Arabic Supplement
            | '\u{0870}'..='\u{08FF}' // Arabic Extended-B, Arabic Extended-A
            | '\u{FB1D}'..='\u{FB4F}' // Hebrew presentation forms
            | '\u{FB50}'..='\u{FDFF}' // Arabic Presentation Forms-A
            | '\u{FE70}'..='\u{FEFF}' // Arabic Presentation Forms-B
            | '\u{10EC0}'..='\u{10EFF}' // Arabic Extended-C
    ) && (character.is_alphanumeric() || bidi_class(character) == BidiClass::NSM)
}

pub(crate) fn word_range_from_chars(
    offset: usize,
    character: char,
    previous: impl Iterator<Item = char>,
    following: impl Iterator<Item = char>,
) -> Range<usize> {
    let kind = CharacterKind::from(character);
    let connects = |next| {
        matches!(
            (kind, CharacterKind::from(next)),
            (CharacterKind::Word, CharacterKind::Word)
                | (CharacterKind::Whitespace, CharacterKind::Whitespace)
        )
    };
    let start = previous
        .take(128)
        .take_while(|character| connects(*character))
        .fold(offset, |offset, character| offset - character.len_utf8());
    let end = following
        .take(128)
        .take_while(|character| connects(*character))
        .fold(offset + character.len_utf8(), |offset, character| {
            offset + character.len_utf8()
        });
    start..end
}

pub(crate) fn word_range_at(text: &str, offset: usize) -> Option<Range<usize>> {
    let mut offset = clip_offset_left(text, offset);
    if offset == text.len() {
        // A click past the last character, as on a Latin word or number that
        // ends a right-to-left paragraph, selects the word ending there.
        let last = text
            .chars()
            .next_back()
            .filter(|c| !matches!(c, '\n' | '\r'))?;
        offset -= last.len_utf8();
    }
    let character = text[offset..].chars().next()?;
    let end = offset + character.len_utf8();
    Some(word_range_from_chars(
        offset,
        character,
        text[..offset].chars().rev(),
        text[end..].chars(),
    ))
}

pub(crate) fn line_range_at(text: &str, offset: usize) -> Range<usize> {
    let offset = clip_offset_left(text, offset);
    let start = text[..offset].rfind('\n').map_or(0, |newline| newline + 1);
    let end = text[offset..]
        .find('\n')
        .map_or(text.len(), |newline| offset + newline);
    start..end
}

fn clip_offset_left(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

#[cfg(test)]
pub(crate) mod tests {
    use super::word_range_at;

    /// The text, where a double-click lands (at the start of the first match, or
    /// at the end of the text for `None`), and the word it selects.
    pub(crate) const RTL_WORD_CASES: &[(&str, Option<&str>, Option<&str>)] = &[
        ("مرحبا بالعالم", Some("حبا"), Some("مرحبا")),
        ("مرحبا بالعالم", Some("بالعالم"), Some("بالعالم")),
        ("قَالَ مُحَمَّدٌ", Some("حَمَّدٌ"), Some("مُحَمَّدٌ")),
        ("قَالَ مُحَمَّدٌ", Some("\u{064F}"), Some("مُحَمَّدٌ")),
        ("שלום עולם", Some("לום"), Some("שלום")),
        ("שָׁלוֹם עוֹלָם", Some("וֹלָם"), Some("עוֹלָם")),
        ("مرحبا، كيف حالك؟", Some("حبا"), Some("مرحبا")),
        ("مرحبا، كيف حالك؟", Some("،"), Some("،")),
        ("مرحبا، كيف حالك؟", Some("حالك"), Some("حالك")),
        ("العام ٢٠٢٦", Some("٢٠"), Some("٢٠٢٦")),
        ("Hello مرحبا world", Some("مرحبا"), Some("مرحبا")),
        ("Hello مرحبا world", Some("world"), Some("world")),
        ("Hello שלום, world", Some("שלום"), Some("שלום")),
        ("تجربة اللغة العربية 2026", None, Some("2026")),
        ("مرحبا GPUI", None, Some("GPUI")),
        ("שלום עולם", None, Some("עולם")),
        ("hello ", None, Some(" ")),
        ("", None, None),
        ("مرحبا\n", None, None),
        ("مرحبا\r\n", None, None),
    ];

    #[test]
    fn test_word_range_at_rtl() {
        for &(text, clicked, expected) in RTL_WORD_CASES {
            let offset = clicked.map_or(text.len(), |clicked| text.find(clicked).unwrap());
            let actual = word_range_at(text, offset).map(|range| &text[range]);
            assert_eq!(actual, expected, "{text:?} at {offset}");
        }
    }

    #[test]
    fn test_word_range_at_cjk_selects_the_whole_phrase() {
        // (text, where a double-click lands, expected selection)
        let cases: &[(&str, &str, &str)] = &[
            ("SELECT '用户登录失败' FROM t", "录", "用户登录失败"),
            ("SELECT 用户名 FROM 用户表", "名", "用户名"),
            ("SELECT 用户名 FROM 用户表", "表", "用户表"),
            ("你好，世界", "好", "你好"),
            ("你好，世界", "世", "世界"),
            ("查询 用户信息", "信", "用户信息"),
            ("こんにちは世界", "に", "こんにちは世界"),
            ("한국어 문장", "어", "한국어"),
            ("订单order_1 完成", "o", "订单order_1"),
            ("😀你好😀", "好", "你好"),
            ("表名（说明）", "名", "表名"),
        ];
        for &(text, clicked, expected) in cases {
            let offset = text.find(clicked).unwrap();
            let actual = word_range_at(text, offset).map(|range| &text[range]);
            assert_eq!(actual, Some(expected), "{text:?} at {offset}");
        }
    }
}
