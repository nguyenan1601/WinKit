//! Chuyển văn bản VNI-Windows và TCVN3 (ABC) sang Unicode dựng sẵn (NFC), và nhận diện chúng.
//!
//! Đầu vào là chuỗi Unicode mà mỗi ký tự là cách Windows-1252 hiển thị một byte cũ, tức thứ
//! nhận được khi chép từ tài liệu Word dùng phông VNI hoặc `.Vn*`. Byte `0x80..=0x9F` có thể
//! đến dưới dạng ký tự Windows-1252 (`“`, `–`) hoặc ký tự điều khiển C1 (`U+0093`, `U+0096`);
//! không bảng mã nào ở đây đặt chữ tiếng Việt trong khoảng đó, nên dạng C1 được đổi về dấu
//! câu Windows-1252 tương ứng.
//!
//! # Nguồn bảng mã
//!
//! - VNI-Windows và TCVN3: bảng `VNI-WIN` và `TCVN3` trong `ukengine/data.cpp` của thư viện
//!   VnConv thuộc dự án UniKey (Phạm Kim Long, GPL-2.0-or-later),
//!   <https://raw.githubusercontent.com/vn-input/ibus-unikey/master/ukengine/data.cpp>.
//! - VNI đã đối chiếu với <https://vietunicode.sourceforge.net/charset/vni.html>. Khác biệt duy
//!   nhất là `ỵ`/`Ỵ`: UniKey dùng một byte `0xEE`/`0xCE`, trang kia ghi `y` + `0xEF`. Cả hai
//!   dạng đều được nhận.
//! - TCVN3 đã đối chiếu với bảng `TCVN5712-1` của GNU libiconv trên toàn bộ các mã dùng chung.
//!
//! # Giới hạn của TCVN3
//!
//! TCVN3 không có mã riêng cho chữ hoa mang thanh. Chỉ `Ă Â Ê Ô Ơ Ư Đ` có mã hoa; "Á" hay "Ệ"
//! được gõ bằng mã chữ thường rồi hiển thị bằng phông hoa như `.VnTimeH`. Thông tin phông không
//! có trong văn bản thuần, nên các chữ đó ra chữ thường ("CéNG" thành "CộNG"). Đoán kiểu chữ
//! theo ngữ cảnh sẽ làm sai những từ vốn viết thường, nên chương trình không đoán.

use std::collections::HashSet;

use unicode_normalization::UnicodeNormalization;

use crate::syllable::is_vietnamese_syllable;

/// Bảng mã tiếng Việt 8 bit thời trước Unicode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LegacyEncoding {
    /// VNI-Windows (phông `VNI-Times`, `VNI-Helve`...).
    Vni,
    /// TCVN3, còn gọi là ABC (phông `.VnTime`, `.VnArial`...).
    Tcvn3,
}

/// Chuyển văn bản VNI-Windows sang Unicode NFC.
///
/// Ký tự không thuộc bảng mã được giữ nguyên. Hàm không tự kiểm tra đầu vào có đúng là VNI hay
/// không; dùng [`detect_legacy_encoding`] cho việc đó.
///
/// ```
/// assert_eq!(winkit_plugins::convert_vni_to_unicode("Vieät Nam"), "Việt Nam");
/// ```
pub fn convert_vni_to_unicode(input: &str) -> String {
    LegacyEncoding::Vni.convert(input)
}

/// Chuyển văn bản TCVN3 (ABC) sang Unicode NFC.
///
/// Chữ hoa mang thanh ra chữ thường, vì TCVN3 không có mã riêng cho chúng ("CéNG" thành "CộNG").
///
/// ```
/// assert_eq!(winkit_plugins::convert_tcvn3_to_unicode("ViÖt Nam"), "Việt Nam");
/// ```
pub fn convert_tcvn3_to_unicode(input: &str) -> String {
    LegacyEncoding::Tcvn3.convert(input)
}

/// Một chữ sau giải mã.
struct Unit {
    output: char,
    /// Có ít nhất một ký tự nguồn được bảng mã dịch thành chữ khác.
    changed: bool,
    /// Ký tự ngoài ASCII mà bảng mã không giải thích được.
    unmapped: bool,
}

impl Unit {
    fn passthrough(c: char) -> Self {
        Self {
            output: c1_to_cp1252(c),
            changed: false,
            unmapped: !c.is_ascii(),
        }
    }

    fn mapped(source: char, output: char) -> Self {
        Self {
            output,
            changed: source != output,
            unmapped: false,
        }
    }
}

impl LegacyEncoding {
    pub(crate) fn convert(self, input: &str) -> String {
        self.units(input).map(|unit| unit.output).nfc().collect()
    }

    /// `true` nếu bảng mã này dịch được ít nhất một chữ trong `input`.
    pub(crate) fn changes(self, input: &str) -> bool {
        self.units(input).any(|unit| unit.changed)
    }

    fn units(self, input: &str) -> impl Iterator<Item = Unit> {
        // Một số ứng dụng tách "ä" thành "a" + dấu rời khi chép; NFC đưa về đúng ký tự của byte.
        let mut chars = input.nfc().peekable();
        std::iter::from_fn(move || {
            let c = chars.next()?;
            Some(match self {
                Self::Tcvn3 => match tcvn3_letter(c) {
                    Some(letter) => Unit::mapped(c, letter),
                    None => Unit::passthrough(c),
                },
                Self::Vni => {
                    let marked = chars.peek().and_then(|&mark| vni_marked(c, mark));
                    match (marked, vni_single(c)) {
                        (Some(letter), _) => {
                            chars.next();
                            Unit {
                                output: letter,
                                changed: true,
                                unmapped: false,
                            }
                        }
                        (None, Some(letter)) => Unit::mapped(c, letter),
                        (None, None) => Unit::passthrough(c),
                    }
                }
            })
        })
    }

    /// Ký tự ngăn cách từ trong văn bản dùng bảng mã này.
    fn is_separator(self, c: char) -> bool {
        match c {
            _ if c.is_ascii() => !c.is_ascii_alphabetic(),
            '\u{80}'..='\u{A0}' | '\u{2010}'..='\u{203A}' | '€' | '™' | '˜' | 'ˆ' => true,
            // VNI không dùng vùng ký hiệu Latin-1; TCVN3 đặt chữ cái ở đó.
            '\u{A1}'..='\u{BF}' => self == Self::Vni,
            _ => c.is_whitespace(),
        }
    }
}

/// Đổi ký tự điều khiển C1 thành ký tự Windows-1252 của cùng byte.
///
/// Theo <https://encoding.spec.whatwg.org/index-windows-1252.txt>; năm byte không được gán
/// (`81 8D 8F 90 9D`) giữ nguyên.
fn c1_to_cp1252(c: char) -> char {
    match c {
        '\u{80}' => '€',
        '\u{82}' => '‚',
        '\u{83}' => 'ƒ',
        '\u{84}' => '„',
        '\u{85}' => '…',
        '\u{86}' => '†',
        '\u{87}' => '‡',
        '\u{88}' => 'ˆ',
        '\u{89}' => '‰',
        '\u{8A}' => 'Š',
        '\u{8B}' => '‹',
        '\u{8C}' => 'Œ',
        '\u{8E}' => 'Ž',
        '\u{91}' => '‘',
        '\u{92}' => '’',
        '\u{93}' => '“',
        '\u{94}' => '”',
        '\u{95}' => '•',
        '\u{96}' => '–',
        '\u{97}' => '—',
        '\u{98}' => '˜',
        '\u{99}' => '™',
        '\u{9A}' => 'š',
        '\u{9B}' => '›',
        '\u{9C}' => 'œ',
        '\u{9E}' => 'ž',
        '\u{9F}' => 'Ÿ',
        c => c,
    }
}

/// Chữ VNI chiếm trọn một byte.
fn vni_single(c: char) -> Option<char> {
    Some(match c {
        'Ñ' => 'Đ',
        'ñ' => 'đ',
        'Ô' => 'Ơ',
        'ô' => 'ơ',
        'Ö' => 'Ư',
        'ö' => 'ư',
        'Í' => 'Í',
        'í' => 'í',
        'Ì' => 'Ì',
        'ì' => 'ì',
        'Æ' => 'Ỉ',
        'æ' => 'ỉ',
        'Ó' => 'Ĩ',
        'ó' => 'ĩ',
        'Ò' => 'Ị',
        'ò' => 'ị',
        'Î' => 'Ỵ',
        'î' => 'ỵ',
        _ => return None,
    })
}

/// Chữ VNI hai byte: nguyên âm rồi đến byte dấu.
///
/// Kiểu chữ theo nguyên âm. Byte dấu có dạng hoa và thường riêng, nhưng dạng lệch kiểu
/// ("Aù") vẫn được nhận vì chỉ có một cách hiểu.
fn vni_marked(base: char, mark: char) -> Option<char> {
    const NONE: Option<char> = None;
    const BREVE: Option<char> = Some('\u{306}');
    const CIRCUMFLEX: Option<char> = Some('\u{302}');
    const ACUTE: Option<char> = Some('\u{301}');
    const GRAVE: Option<char> = Some('\u{300}');
    const HOOK: Option<char> = Some('\u{309}');
    const TILDE: Option<char> = Some('\u{303}');
    const DOT: Option<char> = Some('\u{323}');

    let (shape, tone) = match mark {
        'Ù' | 'ù' => (NONE, ACUTE),
        'Ø' | 'ø' => (NONE, GRAVE),
        'Û' | 'û' => (NONE, HOOK),
        'Õ' | 'õ' => (NONE, TILDE),
        'Ï' | 'ï' => (NONE, DOT),
        'Â' | 'â' => (CIRCUMFLEX, NONE),
        'Á' | 'á' => (CIRCUMFLEX, ACUTE),
        'À' | 'à' => (CIRCUMFLEX, GRAVE),
        'Å' | 'å' => (CIRCUMFLEX, HOOK),
        'Ã' | 'ã' => (CIRCUMFLEX, TILDE),
        'Ä' | 'ä' => (CIRCUMFLEX, DOT),
        'Ê' | 'ê' => (BREVE, NONE),
        'É' | 'é' => (BREVE, ACUTE),
        'È' | 'è' => (BREVE, GRAVE),
        'Ú' | 'ú' => (BREVE, HOOK),
        'Ü' | 'ü' => (BREVE, TILDE),
        'Ë' | 'ë' => (BREVE, DOT),
        _ => return None,
    };
    let base = match (base, shape) {
        ('Ô' | 'ô' | 'Ö' | 'ö', NONE) => vni_single(base)?,
        ('A' | 'a' | 'E' | 'e' | 'O' | 'o' | 'U' | 'u' | 'Y' | 'y', NONE) => base,
        ('A' | 'a' | 'E' | 'e' | 'O' | 'o', CIRCUMFLEX) | ('A' | 'a', BREVE) => base,
        _ => return None,
    };
    // Để NFC tự sắp thứ tự dấu: "ậ" chỉ ghép được theo thứ tự (a + nặng) + mũ.
    let mut composed = [Some(base), shape, tone].into_iter().flatten().nfc();
    composed.next()
}

/// Chữ TCVN3; mỗi chữ một byte.
fn tcvn3_letter(c: char) -> Option<char> {
    Some(match c {
        '\u{A1}' => 'Ă',
        '\u{A2}' => 'Â',
        '\u{A3}' => 'Ê',
        '\u{A4}' => 'Ô',
        '\u{A5}' => 'Ơ',
        '\u{A6}' => 'Ư',
        '\u{A7}' => 'Đ',
        '\u{A8}' => 'ă',
        '\u{A9}' => 'â',
        '\u{AA}' => 'ê',
        '\u{AB}' => 'ô',
        '\u{AC}' => 'ơ',
        '\u{AD}' => 'ư',
        '\u{AE}' => 'đ',
        '\u{B5}' => 'à',
        '\u{B6}' => 'ả',
        '\u{B7}' => 'ã',
        '\u{B8}' => 'á',
        '\u{B9}' => 'ạ',
        '\u{BB}' => 'ằ',
        '\u{BC}' => 'ẳ',
        '\u{BD}' => 'ẵ',
        '\u{BE}' => 'ắ',
        '\u{C6}' => 'ặ',
        '\u{C7}' => 'ầ',
        '\u{C8}' => 'ẩ',
        '\u{C9}' => 'ẫ',
        '\u{CA}' => 'ấ',
        '\u{CB}' => 'ậ',
        '\u{CC}' => 'è',
        '\u{CE}' => 'ẻ',
        '\u{CF}' => 'ẽ',
        '\u{D0}' => 'é',
        '\u{D1}' => 'ẹ',
        '\u{D2}' => 'ề',
        '\u{D3}' => 'ể',
        '\u{D4}' => 'ễ',
        '\u{D5}' => 'ế',
        '\u{D6}' => 'ệ',
        '\u{D7}' => 'ì',
        '\u{D8}' => 'ỉ',
        '\u{DC}' => 'ĩ',
        '\u{DD}' => 'í',
        '\u{DE}' => 'ị',
        '\u{DF}' => 'ò',
        '\u{E1}' => 'ỏ',
        '\u{E2}' => 'õ',
        '\u{E3}' => 'ó',
        '\u{E4}' => 'ọ',
        '\u{E5}' => 'ồ',
        '\u{E6}' => 'ổ',
        '\u{E7}' => 'ỗ',
        '\u{E8}' => 'ố',
        '\u{E9}' => 'ộ',
        '\u{EA}' => 'ờ',
        '\u{EB}' => 'ở',
        '\u{EC}' => 'ỡ',
        '\u{ED}' => 'ớ',
        '\u{EE}' => 'ợ',
        '\u{EF}' => 'ù',
        '\u{F1}' => 'ủ',
        '\u{F2}' => 'ũ',
        '\u{F3}' => 'ú',
        '\u{F4}' => 'ụ',
        '\u{F5}' => 'ừ',
        '\u{F6}' => 'ử',
        '\u{F7}' => 'ữ',
        '\u{F8}' => 'ứ',
        '\u{F9}' => 'ự',
        '\u{FA}' => 'ỳ',
        '\u{FB}' => 'ỷ',
        '\u{FC}' => 'ỹ',
        '\u{FD}' => 'ý',
        '\u{FE}' => 'ỵ',
        _ => return None,
    })
}

/// Phần đầu văn bản đủ để kết luận; giữ `describe` nhanh với văn bản dài.
const DETECT_CHARS: usize = 20_000;

/// Nhận diện văn bản VNI-Windows hoặc TCVN3; nghi ngờ thì trả `None`.
///
/// Mỗi từ có ký tự ngoài ASCII được giải mã thử và phải thành một âm tiết tiếng Việt đúng
/// chính tả. Ngoài ra phải có ít nhất một từ mang dấu hiệu gần như không gặp trong chữ Latin
/// phương Tây (`Vieät`, `ViÖt`, `x·`), để vài từ Pháp hoặc Ý tình cờ hợp lệ ("où", "né") không
/// gây nhận nhầm. Văn bản có chữ chỉ tồn tại trong Unicode (`ă`, `ộ`...) không bao giờ là mã cũ.
///
/// Một từ đứng riêng ("Vieät") cũng trả `None`: chưa đủ bằng chứng.
pub fn detect_legacy_encoding(input: &str) -> Option<LegacyEncoding> {
    if input.is_ascii() {
        return None;
    }
    let sample: String = input.nfc().take(DETECT_CHARS).collect();
    if has_unicode_only_vietnamese(&sample) {
        return None;
    }
    let vni = looks_encoded_as(LegacyEncoding::Vni, &sample);
    let tcvn3 = looks_encoded_as(LegacyEncoding::Tcvn3, &sample);
    match (vni, tcvn3) {
        (true, false) => Some(LegacyEncoding::Vni),
        (false, true) => Some(LegacyEncoding::Tcvn3),
        _ => None,
    }
}

/// Có chữ tiếng Việt nằm ngoài Windows-1252, nên không thể là byte cũ hiển thị nhầm.
pub(crate) fn has_unicode_only_vietnamese(input: &str) -> bool {
    input.nfc().any(|c| {
        matches!(
            c,
            'Ă' | 'ă' | 'Đ' | 'đ' | 'Ĩ' | 'ĩ' | 'Ũ' | 'ũ' | 'Ơ' | 'ơ' | 'Ư' | 'ư' | 'Ạ'..='ỹ'
        )
    })
}

fn looks_encoded_as(encoding: LegacyEncoding, sample: &str) -> bool {
    let mut decoded_words = HashSet::new();
    let (mut good, mut bad) = (0_usize, 0_usize);
    let (mut plain_good, mut plain_bad) = (0_usize, 0_usize);
    let mut distinctive = false;

    for word in sample.split(|c| encoding.is_separator(c)) {
        if word.is_empty() || word == "·" {
            continue;
        }
        let units: Vec<Unit> = encoding.units(word).collect();
        let decoded: String = units.iter().map(|unit| unit.output).nfc().collect();
        let has_vowel = decoded.nfd().any(|c| "aeiouyAEIOUY".contains(c));

        if word.is_ascii() {
            // Chữ viết tắt không nguyên âm ("TP", "HCM") không nói lên điều gì.
            if has_vowel {
                if is_vietnamese_syllable(word) {
                    plain_good += 1;
                } else {
                    plain_bad += 1;
                }
            }
            continue;
        }
        if units.iter().any(|unit| unit.unmapped) || is_measure_unit(word) {
            bad += 1;
        } else if !has_vowel {
            // "N§" (NĐ), "®" (đ) sau số tiền: hợp lệ nhưng không phải bằng chứng.
        } else if !is_vietnamese_syllable(&decoded) {
            bad += 1;
        } else if units.iter().any(|unit| unit.changed) {
            good += 1;
            distinctive |= is_distinctive(encoding, word);
            decoded_words.insert(decoded.to_lowercase());
        }
    }

    if !distinctive {
        return false;
    }
    match decoded_words.len() {
        // Cụm ngắn như "ViÖt Nam": mọi từ phải khớp và phải có từ thứ hai làm chứng.
        1 | 2 => bad == 0 && plain_bad == 0 && good + plain_good >= 2,
        // Đoạn dài: cho phép ít tên riêng nước ngoài, nhưng phần lớn phải là tiếng Việt.
        _ => bad * 8 <= good && good + plain_good >= bad + plain_bad,
    }
}

/// "µm", "N·m" giải mã theo TCVN3 thành "àm", "Nãm" đúng chính tả nên phải loại riêng.
fn is_measure_unit(word: &str) -> bool {
    matches!(word, "µ" | "µm" | "µs" | "µg" | "N·m" | "kN·m" | "n·m")
}

/// Từ có tổ hợp ký tự gần như không xuất hiện trong ngôn ngữ châu Âu viết đúng.
fn is_distinctive(encoding: LegacyEncoding, word: &str) -> bool {
    let chars: Vec<char> = word.chars().collect();
    let last = chars.len().saturating_sub(1);
    match encoding {
        // Bỏ "ï" và "où": tiếng Pháp có "Thaï", "haï", "où".
        LegacyEncoding::Vni => chars.windows(2).any(|pair| {
            vni_marked(pair[0], pair[1]).is_some()
                && !matches!(pair[1], 'ï' | 'Ï')
                && !matches!(pair, ['o' | 'O', 'ù' | 'Ù'])
        }),
        LegacyEncoding::Tcvn3 => chars.iter().enumerate().any(|(index, &c)| match c {
            // Dấu chấm giữa còn là phép nhân và gạch nối Catalan khi nằm trong từ.
            '·' => index > 0 && index == last,
            '\u{A1}'..='\u{BE}' => chars.len() > 1,
            // Chữ hoa có dấu ngay sau chữ thường, như "ViÖt".
            '\u{C0}'..='\u{DE}' if c != '×' => index > 0 && chars[index - 1].is_lowercase(),
            _ => false,
        }),
    }
}

#[cfg(test)]
mod tests;
