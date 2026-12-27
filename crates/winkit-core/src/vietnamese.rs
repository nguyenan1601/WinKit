//! Chuẩn hóa và chấm điểm tìm kiếm tiếng Việt.
//!
//! Mỗi mục tìm kiếm nên tính sẵn hai khóa một lần khi lập chỉ mục: [`accent_key`] (giữ dấu) và
//! [`fold_vietnamese`] (bỏ dấu). Mỗi truy vấn tạo một [`PreparedQuery`] rồi gọi
//! [`PreparedQuery::score`] trên từng mục mà không cấp phát bộ nhớ.
//!
//! | Vị trí khớp | Bỏ dấu | Đúng dấu (truy vấn có dấu) |
//! |---|---:|---:|
//! | Trùng toàn bộ | 400 | 800 |
//! | Tiền tố | 300 | 700 |
//! | Đầu từ | 200 | 600 |
//! | Chuỗi con | 100 | 500 |
//!
//! Cộng thêm 1–50 điểm độ gọn (mục càng sát độ dài truy vấn càng cao), và 50 điểm nếu truy vấn
//! không dấu xuất hiện nguyên dạng trong khóa giữ dấu.

use memchr::memmem::Finder;
use unicode_normalization::UnicodeNormalization;

/// Khoảng cách tối thiểu giữa các hạng là 100, nên tổng điểm thưởng phải luôn nhỏ hơn 100 với mọi
/// hạng không phải "trùng toàn bộ" (49 + 50 = 99).
const COMPACT_BONUS: usize = 50;
const LITERAL_BONUS: u32 = 50;
const ACCENT_TIER_OFFSET: u32 = 400;

/// Bỏ dấu và chuyển thường `input`, ghi vào `out` (nội dung cũ bị xóa, vùng nhớ được dùng lại).
///
/// Chỉ bỏ dấu tổ hợp trong khối U+0300–U+036F để không làm hỏng các hệ chữ khác và emoji.
pub fn fold_into(input: &str, out: &mut String) {
    out.clear();
    if input.is_ascii() {
        out.push_str(input);
        out.make_ascii_lowercase();
        return;
    }
    out.reserve(input.len());
    for c in input.nfd() {
        match c {
            '\u{0300}'..='\u{036F}' => {}
            // Các chữ D gạch ngang trông giống hệt nhau nhưng không có phân rã Unicode.
            'đ' | 'Đ' | 'Ð' | 'ð' | 'Ɖ' | 'ɖ' => out.push('d'),
            _ => out.extend(c.to_lowercase()),
        }
    }
}

/// Bản trả `String` mới của [`fold_into`].
pub fn fold_vietnamese(input: &str) -> String {
    let mut out = String::new();
    fold_into(input, &mut out);
    out
}

/// Khóa so khớp đúng dấu: chuẩn hóa NFC rồi chuyển thường.
///
/// Vị trí đặt dấu khác nhau vẫn cho khóa khác nhau: `hoà` và `hòa` chỉ khớp ở tầng bỏ dấu.
pub fn accent_key(input: &str) -> String {
    if input.is_ascii() {
        input.to_ascii_lowercase()
    } else {
        input.nfc().flat_map(char::to_lowercase).collect()
    }
}

/// Truy vấn đã chuẩn hóa, tạo một lần rồi dùng để chấm điểm nhiều mục.
#[derive(Debug, Clone)]
pub struct PreparedQuery {
    accent: Needle,
    folded: Needle,
    has_diacritics: bool,
}

impl PreparedQuery {
    /// Chuẩn hóa `raw`. Trả `None` nếu sau khi bỏ dấu và khoảng trắng hai đầu không còn gì.
    pub fn new(raw: &str) -> Option<Self> {
        let folded = fold_vietnamese(raw);
        let folded = folded.trim();
        if folded.is_empty() {
            return None;
        }
        let accent = accent_key(raw);
        let accent = accent.trim();
        Some(Self {
            has_diacritics: accent != folded,
            accent: Needle::new(accent),
            folded: Needle::new(folded),
        })
    }

    /// Khóa giữ dấu của truy vấn.
    pub fn accent(&self) -> &str {
        &self.accent.text
    }

    /// Khóa bỏ dấu của truy vấn.
    pub fn folded(&self) -> &str {
        &self.folded.text
    }

    /// Truy vấn có chứa dấu tiếng Việt (hoặc ký tự có dấu khác) hay không.
    pub fn has_diacritics(&self) -> bool {
        self.has_diacritics
    }

    /// Chấm điểm một mục, `None` nếu không khớp. Không cấp phát bộ nhớ.
    ///
    /// `target_accent` và `target_folded` phải là kết quả của [`accent_key`] và
    /// [`fold_vietnamese`] trên cùng một chuỗi.
    pub fn score(&self, target_accent: &str, target_folded: &str) -> Option<u32> {
        // Khớp đúng dấu luôn kéo theo khớp bỏ dấu, nên đây cũng là bộ lọc nhanh cho cả hai tầng.
        let folded = self.folded.score(target_folded)?;
        if self.has_diacritics {
            return Some(
                self.accent
                    .score(target_accent)
                    .map_or(folded, |accent| accent + ACCENT_TIER_OFFSET),
            );
        }
        let literal = self
            .accent
            .finder
            .find(target_accent.as_bytes())
            .map_or(0, |_| LITERAL_BONUS);
        Some(folded + literal)
    }
}

/// Chấm điểm một cặp chuỗi lẻ. Khi chấm nhiều mục hãy dùng [`PreparedQuery`] với khóa tính sẵn.
pub fn score_vietnamese_match(query: &str, target: &str) -> Option<u32> {
    PreparedQuery::new(query)?.score(&accent_key(target), &fold_vietnamese(target))
}

#[derive(Debug, Clone)]
struct Needle {
    text: Box<str>,
    chars: usize,
    /// Độ dài byte của ký tự đầu: bước nhảy khi tìm lần xuất hiện kế tiếp, có thể gối nhau.
    first_len: usize,
    finder: Finder<'static>,
}

impl Needle {
    fn new(text: &str) -> Self {
        Self {
            text: text.into(),
            chars: text.chars().count(),
            first_len: text.chars().next().map_or(1, char::len_utf8),
            finder: Finder::new(text.as_bytes()).into_owned(),
        }
    }

    /// Điểm hạng (100–400) cộng độ gọn (1–50).
    fn score(&self, target: &str) -> Option<u32> {
        let first = self.finder.find(target.as_bytes())?;
        let tier = if first == 0 {
            if target.len() == self.text.len() {
                400
            } else {
                300
            }
        } else if self.has_word_start(target, first) {
            200
        } else {
            100
        };
        // Chỉ cần đếm tới ngưỡng bão hòa, tránh duyệt hết chuỗi dài.
        let longest = self.chars + COMPACT_BONUS - 1;
        let extra = target.chars().take(longest).count() - self.chars;
        Some(tier + (COMPACT_BONUS - extra) as u32)
    }

    fn has_word_start(&self, target: &str, mut at: usize) -> bool {
        loop {
            let boundary = target[..at]
                .chars()
                .next_back()
                .is_none_or(|previous| !previous.is_alphanumeric());
            if boundary {
                return true;
            }
            let from = at + self.first_len;
            match self.finder.find(&target.as_bytes()[from..]) {
                Some(offset) => at = from + offset,
                None => return false,
            }
        }
    }
}
