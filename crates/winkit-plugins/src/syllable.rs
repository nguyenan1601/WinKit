//! Kiểm tra một từ có phải âm tiết tiếng Việt viết đúng chính tả hay không.
//!
//! Bộ nhận diện bảng mã cũ dựa vào đây: giải mã nhầm hầu như luôn sinh ra chuỗi không phải
//! âm tiết ("ViÖt" đọc theo VNI, "café" đọc theo TCVN3).

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

const INITIALS: [&str; 28] = [
    // Phụ âm ghép dài đứng trước để được thử trước.
    "ngh", "ch", "gh", "gi", "kh", "ng", "nh", "ph", "qu", "th", "tr", "b", "c", "d", "đ", "g", "h",
    "k", "l", "m", "n", "p", "r", "s", "t", "v", "x", "",
];

/// Mọi vần (đã bỏ thanh) được dùng trong từ tiếng Việt thông thường.
const RHYMES: &[&str] = &[
    "a", "ac", "ach", "ai", "am", "an", "ang", "anh", "ao", "ap", "at", "au", "ay", "ăc", "ăm",
    "ăn", "ăng", "ăp", "ăt", "âc", "âm", "ân", "âng", "âp", "ât", "âu", "ây", "e", "ec", "em",
    "en", "eng", "eo", "ep", "et", "ê", "êch", "êm", "ên", "ênh", "êp", "êt", "êu", "i", "ia",
    "ich", "iêc", "iêm", "iên", "iêng", "iêp", "iêt", "iêu", "im", "in", "inh", "ip", "it", "iu",
    "o", "oa", "oac", "oach", "oai", "oam", "oan", "oang", "oanh", "oao", "oap", "oat", "oay",
    "oăc", "oăm", "oăn", "oăng", "oăt", "oc", "oe", "oen", "oeo", "oet", "oi", "om", "on", "ong",
    "ooc", "oong", "op", "ot", "ô", "ôc", "ôi", "ôm", "ôn", "ông", "ôp", "ôt", "ơ", "ơi", "ơm",
    "ơn", "ơp", "ơt", "u", "ua", "uân", "uâng", "uât", "uây", "uc", "uê", "uêch", "uênh", "ui",
    "um", "un", "ung", "uôc", "uôi", "uôm", "uôn", "uông", "uôt", "uơ", "up", "ut", "uy", "uya",
    "uych", "uyên", "uyêt", "uynh", "uyp", "uyt", "uyu", "ư", "ưa", "ưc", "ưi", "ưng", "ươc",
    "ươi", "ươm", "ươn", "ương", "ươp", "ươt", "ươu", "ưt", "ưu", "y", "yêm", "yên", "yêng", "yêt",
    "yêu", "ych", "ynh", "yt",
];

const ACUTE: char = '\u{301}';
const DOT_BELOW: char = '\u{323}';

fn is_tone(c: char) -> bool {
    matches!(c, '\u{300}' | ACUTE | '\u{303}' | '\u{309}' | DOT_BELOW)
}

/// Phân biệt được cả thanh đặt sai chỗ và thanh không đi với phụ âm cuối tắc.
/// Chấp nhận hai kiểu đặt dấu `hòa`/`hoà`.
pub(crate) fn is_vietnamese_syllable(word: &str) -> bool {
    // Âm tiết dài nhất là "nghiêng" (7 chữ).
    if word.is_empty() || word.chars().count() > 7 {
        return false;
    }
    let mut toneless = String::with_capacity(word.len());
    let mut tone = None;
    for c in word.chars().flat_map(char::to_lowercase) {
        let mut letter = String::new();
        for part in std::iter::once(c).nfd() {
            if is_tone(part) {
                if tone.is_some() {
                    return false;
                }
                tone = Some((part, toneless.chars().count()));
            } else {
                letter.push(part);
            }
        }
        toneless.extend(letter.nfc());
    }
    if toneless.contains(is_combining_mark) {
        return false;
    }
    INITIALS.iter().any(|initial| {
        toneless
            .strip_prefix(initial)
            .is_some_and(|rhyme| spells(initial, rhyme, tone))
    })
}

fn spells(initial: &str, rhyme: &str, tone: Option<(char, usize)>) -> bool {
    if !RHYMES.contains(&rhyme) {
        return false;
    }
    let front = rhyme.starts_with(['e', 'ê', 'i', 'y']);
    let fits_initial = match initial {
        "k" => front,
        "gh" | "ngh" => front && !rhyme.starts_with('y'),
        "c" | "ng" => !front,
        "g" => !front || rhyme.starts_with('i'),
        // "qu" đã chứa âm đệm, nên "quo" và "quu" không tồn tại.
        "qu" => !rhyme.starts_with(['o', 'u', 'ư', 'i']),
        _ => true,
    };
    let fits_y = match rhyme {
        "y" => matches!(initial, "" | "h" | "k" | "l" | "m" | "qu" | "s" | "t" | "v"),
        "yên" | "yêt" => matches!(initial, "" | "qu"),
        "ych" | "ynh" | "yt" => initial == "qu",
        _ if rhyme.starts_with('y') => initial.is_empty(),
        _ => true,
    };
    if !fits_initial || !fits_y {
        return false;
    }

    let stopped = rhyme.ends_with(['c', 'p', 't']) || rhyme.ends_with("ch");
    let Some((mark, position)) = tone else {
        return !stopped;
    };
    if stopped && !matches!(mark, ACUTE | DOT_BELOW) {
        return false;
    }
    let onset = initial.chars().count();
    match position.checked_sub(onset) {
        Some(offset) => tone_fits(rhyme, offset),
        // Lối gõ cũ "qúy", "gía" đặt thanh lên chữ cuối của "qu"/"gi".
        None => {
            matches!(initial, "qu" | "gi") && position + 1 == onset && matches!(rhyme, "y" | "a")
        }
    }
}

/// Thanh có nằm đúng nguyên âm mang thanh của vần hay không.
fn tone_fits(rhyme: &str, offset: usize) -> bool {
    if matches!(rhyme, "oa" | "oe" | "uy") {
        return offset < 2;
    }
    let vowels: Vec<char> = rhyme
        .chars()
        .take_while(|c| !matches!(c, 'c' | 'h' | 'm' | 'n' | 'p' | 't' | 'g'))
        .collect();
    let has_final = vowels.len() < rhyme.chars().count();
    let expected = vowels
        .iter()
        .rposition(|c| matches!(c, 'ă' | 'â' | 'ê' | 'ô' | 'ơ' | 'ư'))
        .unwrap_or(match vowels.len() {
            1 => 0,
            2 if !has_final => 0,
            _ => 1,
        });
    offset == expected
}

#[cfg(test)]
mod tests {
    use super::is_vietnamese_syllable;

    #[test]
    fn accepts_real_syllables() {
        let text = "Cộng hòa hoà xã hội chủ nghĩa Việt Nam Độc lập Tự do Hạnh phúc nghiêng khuỷu \
                    ngoài thuở quốc quyết quỳnh quý qúy giếng gì giá gía khuya được người ưu tiên \
                    yêu ý kỹ thuật xoong oóc hươu huýt nguyễn cười mía của mùa thủy thuỷ loay hoay \
                    rượu đường tuần huệ quờ quạng gỗ ghế nghỉ kẻ cá";
        for word in text.split_whitespace() {
            assert!(is_vietnamese_syllable(word), "{word}");
        }
    }

    #[test]
    fn rejects_misspelled_or_foreign_words() {
        let text = "cằt mảt cộngg ngê cê kà gế nghà windows straße café puị nảc aó toań dỷ quoc \
                    viet hello thanhs zà fò w";
        for word in text.split_whitespace() {
            assert!(!is_vietnamese_syllable(word), "{word}");
        }
        assert!(!is_vietnamese_syllable("ke\u{301}\u{300}"), "hai thanh");
        assert!(
            !is_vietnamese_syllable("a\u{30A}"),
            "dấu không thuộc tiếng Việt"
        );
        assert!(!is_vietnamese_syllable(""));
    }
}
