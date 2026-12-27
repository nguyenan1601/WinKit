//! Phân tích chuỗi số tiền và đọc số tiền đồng thành chữ.

use unicode_normalization::UnicodeNormalization;

const DIGITS: [&str; 10] = [
    "không", "một", "hai", "ba", "bốn", "năm", "sáu", "bảy", "tám", "chín",
];

const BILLION: u128 = 1_000_000_000;

/// Chuỗi dài hơn mức này chắc chắn không phải một số tiền. `u128` có tối đa 39 chữ số.
const MAX_INPUT_BYTES: usize = 128;

/// Đọc số tiền đồng thành chữ, viết thường, ví dụ `"một triệu hai trăm nghìn đồng"`.
///
/// Dùng chuẩn miền Bắc: "nghìn" (không phải "ngàn"), "linh" (không phải "lẻ"),
/// và "tư" khi hàng đơn vị là 4 đứng sau "mươi" ("hai mươi tư", nhưng "mười bốn", "linh bốn").
///
/// Từ một tỷ trở lên, số được chia thành từng cụm chín chữ số và cụm thứ `k` được đọc kèm
/// `k` chữ "tỷ": 10¹² là "một nghìn tỷ", 10¹⁵ là "một triệu tỷ", 10¹⁸ là "một tỷ tỷ".
/// Cụm bằng 0 được bỏ qua.
///
/// ```
/// assert_eq!(
///     winkit_plugins::read_vnd_amount(1_005_000),
///     "một triệu không trăm linh năm nghìn đồng"
/// );
/// ```
pub fn read_vnd_amount(amount: u128) -> String {
    let mut words: Vec<&'static str> = Vec::new();
    if amount == 0 {
        words.push(DIGITS[0]);
    } else {
        // u128::MAX < 10^45 nên năm cụm chín chữ số là đủ.
        let mut blocks = [0_u128; 5];
        let mut rest = amount;
        for block in &mut blocks {
            *block = rest % BILLION;
            rest /= BILLION;
        }
        for (power, &block) in blocks.iter().enumerate().rev() {
            if block == 0 {
                continue;
            }
            push_block(block, &mut words);
            words.extend(std::iter::repeat_n("tỷ", power));
        }
    }
    words.push("đồng");
    words.join(" ")
}

/// Đọc một cụm khác 0 và nhỏ hơn một tỷ.
fn push_block(block: u128, words: &mut Vec<&'static str>) {
    let groups = [
        (block / 1_000_000, Some("triệu")),
        (block / 1_000 % 1_000, Some("nghìn")),
        (block % 1_000, None),
    ];
    for (value, unit) in groups {
        if value == 0 {
            continue;
        }
        // Chỉ nhóm đầu tiên của cả số mới được lược "không trăm".
        push_group(value as usize, words.is_empty(), words);
        words.extend(unit);
    }
}

/// Đọc một nhóm ba chữ số, `1..=999`.
fn push_group(value: usize, leading: bool, words: &mut Vec<&'static str>) {
    let (hundreds, tens, ones) = (value / 100, value / 10 % 10, value % 10);
    let has_hundreds = hundreds > 0 || !leading;
    if has_hundreds {
        words.extend([DIGITS[hundreds], "trăm"]);
    }
    match tens {
        0 if ones > 0 && has_hundreds => words.push("linh"),
        0 => {}
        1 => words.push("mười"),
        _ => words.extend([DIGITS[tens], "mươi"]),
    }
    match (tens, ones) {
        (_, 0) => {}
        (2.., 1) => words.push("mốt"),
        (2.., 4) => words.push("tư"),
        (1.., 5) => words.push("lăm"),
        _ => words.push(DIGITS[ones]),
    }
}

/// Phân tích một chuỗi số tiền; trả `None` khi chuỗi sai dạng hoặc có thể hiểu nhiều cách.
///
/// Chấp nhận:
/// - số liền từ bốn chữ số: `1200000`;
/// - số tách nhóm ba bằng đúng một loại dấu `.`, `,` hoặc khoảng trắng: `1.200.000`,
///   có thể kèm phần lẻ bằng 0 kiểu kế toán: `1.200.000,00`;
/// - ký hiệu tiền ở trước hoặc sau: `đ`, `₫`, `đồng`, `dong`, `vnd`, `vnđ`;
/// - cách viết tắt với `k`/`nghìn`/`ngàn`, `tr`/`triệu`, `tỷ`/`tỉ`: `500k`, `1,5 triệu`, `1tr2`,
///   `1 tỷ 200 triệu`, `5 nghìn tỷ`.
///
/// Các quyết định có chủ ý:
/// - Số trần 1–3 chữ số (`7`, `365`) bị từ chối, vì trong ô tìm kiếm đó thường là một phần tên
///   ứng dụng hoặc tệp. Thêm đơn vị là đọc được: `500đ`, `500k`.
/// - Số có 0 ở đầu bị từ chối (số điện thoại, mã số), trừ phần nguyên của `0,5 triệu`.
/// - `1.500 triệu` và `1,500 tỷ` bị từ chối: dấu ngăn có thể là hàng nghìn hoặc thập phân,
///   và đoán sai lệch tới một nghìn lần. `1500 triệu` và `1,5 tỷ` thì rõ ràng.
/// - Bốn nhóm ngăn bằng dấu chấm trông như địa chỉ IPv4 (`10.100.200.150`) bị từ chối, trừ khi
///   có ký hiệu tiền. `1.000.000.000` không bị ảnh hưởng vì `000` không phải octet hợp lệ.
/// - Chữ `d` trần không được coi là đồng, vì `30d` thường là 30 ngày.
pub fn parse_amount(input: &str) -> Option<u128> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_INPUT_BYTES {
        return None;
    }
    let text: String = trimmed
        .nfc()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            '\u{A0}' | '\u{202F}' | '\u{2009}' => ' ',
            // Chữ eth gần như trùng hình với đ và hay xuất hiện khi chép từ tài liệu cũ.
            'ð' => 'đ',
            c => c,
        })
        .collect();

    let (number, has_currency) = strip_currency(&text)?;
    if number.ends_with(|c: char| c.is_ascii_digit()) && !number.contains(char::is_alphabetic) {
        parse_plain(number, has_currency)
    } else {
        parse_shorthand(number)
    }
}

/// Bỏ ký hiệu tiền ở một đầu. `None` nếu có ký hiệu ở cả hai đầu.
fn strip_currency(text: &str) -> Option<(&str, bool)> {
    const SUFFIXES: [&str; 6] = ["đồng", "dong", "vnđ", "vnd", "đ", "₫"];
    const PREFIXES: [&str; 4] = ["vnđ", "vnd", "đ", "₫"];
    let suffix = SUFFIXES.iter().find_map(|s| text.strip_suffix(s));
    let body = suffix.unwrap_or(text).trim_end();
    let prefix = PREFIXES.iter().find_map(|p| body.strip_prefix(p));
    match (prefix, suffix) {
        (Some(_), Some(_)) => None,
        (Some(rest), None) => Some((rest.trim_start(), true)),
        (None, _) => Some((body, suffix.is_some())),
    }
}

/// Số không có đơn vị `k`/`tr`/`tỷ`.
fn parse_plain(text: &str, has_currency: bool) -> Option<u128> {
    match parse_integer(text)? {
        Integer { grouped: false, .. } if text.len() < 4 && !has_currency => None,
        Integer { grouped: true, .. } if !has_currency && looks_like_ipv4(text) => None,
        integer => Some(integer.value),
    }
}

fn looks_like_ipv4(text: &str) -> bool {
    text.split('.').count() == 4
        && text.split('.').all(|octet| {
            octet.parse::<u8>().is_ok() && (octet.len() == 1 || !octet.starts_with('0'))
        })
}

struct Integer {
    value: u128,
    grouped: bool,
}

/// Số nguyên viết liền hoặc tách nhóm ba bằng một loại dấu duy nhất.
fn parse_integer(text: &str) -> Option<Integer> {
    let Some(separator) = text.chars().find(|c| !c.is_ascii_digit()) else {
        return Some(Integer {
            value: parse_digits(text)?,
            grouped: false,
        });
    };
    let zero_fraction = match separator {
        '.' => ",00",
        ',' => ".00",
        ' ' => "",
        _ => return None,
    };
    let text = text.strip_suffix(zero_fraction).unwrap_or(text);
    let mut groups = text.split(separator);
    let first = groups.next()?;
    if first.is_empty() || first.len() > 3 || first.starts_with('0') {
        return None;
    }
    let mut digits = first.to_owned();
    for group in groups {
        if group.len() != 3 {
            return None;
        }
        digits.push_str(group);
    }
    Some(Integer {
        value: parse_digits(&digits)?,
        grouped: true,
    })
}

/// Chỉ chữ số ASCII, không có 0 thừa ở đầu, không tràn `u128`.
fn parse_digits(text: &str) -> Option<u128> {
    let valid = !text.is_empty()
        && text.bytes().all(|b| b.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'));
    if valid { text.parse().ok() } else { None }
}

/// Chuỗi các cặp "số + đơn vị" với đơn vị giảm dần, ví dụ `1 tỷ 200 triệu` hay `1tr2`.
fn parse_shorthand(text: &str) -> Option<u128> {
    let mut rest = text;
    let mut total = 0_u128;
    let mut previous_scale: Option<u128> = None;

    while !rest.is_empty() {
        let unit_start = rest.find(char::is_alphabetic)?;
        let (number, tail) = rest.split_at(unit_start);
        let number = number.trim_end();
        let (scale, tail) = take_scale(tail)?;

        let value = match previous_scale {
            None => scaled_number(number, scale)?,
            Some(previous) => {
                // "1 tỷ 1200 triệu" hoặc "1 triệu 2 tỷ" không phải cách viết bình thường.
                let value = parse_digits(number)?.checked_mul(scale)?;
                if value == 0 || value >= previous {
                    return None;
                }
                value
            }
        };
        total = total.checked_add(value)?;
        previous_scale = Some(scale);

        // "1tr2" là 1,2 triệu và "1tr250" là 1,25 triệu: phần đuôi dính liền là phần thập phân.
        let digits_end = tail
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(tail.len());
        if digits_end == tail.len() {
            if digits_end > 0 {
                if digits_end > 3 || number.contains(['.', ',']) {
                    return None;
                }
                total = total.checked_add(scaled_fraction(tail, scale)?)?;
            }
            return Some(total);
        }
        // Phần thập phân chỉ có nghĩa ở cặp cuối; "1,5 tỷ 200 triệu" là chuỗi viết nhầm.
        if number.contains(['.', ',']) {
            return None;
        }
        rest = tail.trim_start();
    }
    None
}

/// Tách đơn vị ở đầu chuỗi, kể cả dạng ghép như "nghìn tỷ".
fn take_scale(text: &str) -> Option<(u128, &str)> {
    let (mut scale, mut rest) = take_unit(text)?;
    while let Some((BILLION, tail)) = take_unit(rest.trim_start()) {
        scale = scale.checked_mul(BILLION)?;
        rest = tail;
    }
    Some((scale, rest))
}

fn take_unit(text: &str) -> Option<(u128, &str)> {
    let end = text
        .find(|c: char| !c.is_alphabetic())
        .unwrap_or(text.len());
    let (word, rest) = text.split_at(end);
    let scale = match word {
        "k" | "nghìn" | "ngàn" | "nghin" | "ngan" => 1_000,
        "tr" | "triệu" | "trieu" => 1_000_000,
        "tỷ" | "tỉ" | "ty" | "ti" => BILLION,
        _ => return None,
    };
    Some((scale, rest))
}

/// Số đứng trước đơn vị: số nguyên, số tách nhóm, hoặc số thập phân.
fn scaled_number(number: &str, scale: u128) -> Option<u128> {
    if let Some((whole, fraction)) = number.split_once(['.', ','])
        && !fraction.contains(['.', ','])
    {
        if fraction.len() == 3 && whole != "0" {
            return None;
        }
        return parse_digits(whole)?
            .checked_mul(scale)?
            .checked_add(scaled_fraction(fraction, scale)?);
    }
    parse_integer(number)?.value.checked_mul(scale)
}

/// Giá trị của phần thập phân `0,<digits>` nhân `scale`; phải ra số đồng nguyên.
fn scaled_fraction(digits: &str, scale: u128) -> Option<u128> {
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let divisor = 10_u128.checked_pow(u32::try_from(digits.len()).ok()?)?;
    let product = digits.parse::<u128>().ok()?.checked_mul(scale)?;
    (product % divisor == 0).then_some(product / divisor)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chuỗi kỳ vọng được viết tay theo quy tắc đọc số, không sinh từ chương trình.
    #[test]
    fn reads_amounts_like_a_northern_speaker() {
        let cases: &[(u128, &str)] = &[
            (0, "không"),
            (1, "một"),
            (4, "bốn"),
            (5, "năm"),
            (10, "mười"),
            (11, "mười một"),
            (14, "mười bốn"),
            (15, "mười lăm"),
            (19, "mười chín"),
            (20, "hai mươi"),
            (21, "hai mươi mốt"),
            (24, "hai mươi tư"),
            (25, "hai mươi lăm"),
            (91, "chín mươi mốt"),
            (99, "chín mươi chín"),
            (100, "một trăm"),
            (101, "một trăm linh một"),
            (104, "một trăm linh bốn"),
            (105, "một trăm linh năm"),
            (110, "một trăm mười"),
            (111, "một trăm mười một"),
            (115, "một trăm mười lăm"),
            (121, "một trăm hai mươi mốt"),
            (555, "năm trăm năm mươi lăm"),
            (999, "chín trăm chín mươi chín"),
            (1_000, "một nghìn"),
            (1_001, "một nghìn không trăm linh một"),
            (1_010, "một nghìn không trăm mười"),
            (1_015, "một nghìn không trăm mười lăm"),
            (1_021, "một nghìn không trăm hai mươi mốt"),
            (1_100, "một nghìn một trăm"),
            (5_000, "năm nghìn"),
            (10_000, "mười nghìn"),
            (15_500, "mười lăm nghìn năm trăm"),
            (21_000, "hai mươi mốt nghìn"),
            (105_000, "một trăm linh năm nghìn"),
            (
                999_999,
                "chín trăm chín mươi chín nghìn chín trăm chín mươi chín",
            ),
            (1_000_000, "một triệu"),
            (1_000_001, "một triệu không trăm linh một"),
            (1_005_000, "một triệu không trăm linh năm nghìn"),
            (1_050_000, "một triệu không trăm năm mươi nghìn"),
            (1_200_000, "một triệu hai trăm nghìn"),
            (
                1_234_567,
                "một triệu hai trăm ba mươi tư nghìn năm trăm sáu mươi bảy",
            ),
            (15_000_000, "mười lăm triệu"),
            (100_000_000, "một trăm triệu"),
            (1_000_000_000, "một tỷ"),
            (1_000_000_005, "một tỷ không trăm linh năm"),
            (1_000_500_000, "một tỷ năm trăm nghìn"),
            (1_005_000_000, "một tỷ không trăm linh năm triệu"),
            (2_500_000_000, "hai tỷ năm trăm triệu"),
            (21_000_000_000, "hai mươi mốt tỷ"),
            (1_000_000_000_000, "một nghìn tỷ"),
            (1_500_000_000_000, "một nghìn năm trăm tỷ"),
            (
                1_005_000_000_001,
                "một nghìn không trăm linh năm tỷ không trăm linh một",
            ),
            (1_000_000_000_000_000, "một triệu tỷ"),
            (
                2_015_000_000_000_000,
                "hai triệu không trăm mười lăm nghìn tỷ",
            ),
            (1_000_000_000_000_000_000, "một tỷ tỷ"),
            (
                1_000_000_001_000_000_000,
                "một tỷ tỷ không trăm linh một tỷ",
            ),
            (1_000_000_000_000_000_000_000, "một nghìn tỷ tỷ"),
            (1_000_000_000_000_000_000_000_000_000, "một tỷ tỷ tỷ"),
        ];
        assert!(cases.len() >= 40);
        for &(amount, words) in cases {
            assert_eq!(
                read_vnd_amount(amount),
                format!("{words} đồng"),
                "đọc {amount}"
            );
        }
    }

    /// Bộ đọc ngược độc lập: cộng dồn giá trị từng từ theo nghĩa của nó.
    fn value_of(text: &str) -> u128 {
        let (mut total, mut block, mut group, mut digit) = (0_u128, 0_u128, 0_u128, 0_u128);
        let words: Vec<&str> = text.split(' ').collect();
        let mut index = 0;
        while index < words.len() {
            match words[index] {
                "trăm" => (group, digit) = (digit * 100, 0),
                "mươi" => (group, digit) = (group + digit * 10, 0),
                "mười" => group += 10,
                "linh" => {}
                "triệu" => {
                    (block, group, digit) = (block + (group + digit) * 1_000_000, 0, 0);
                }
                "nghìn" => (block, group, digit) = (block + (group + digit) * 1_000, 0, 0),
                "tỷ" | "đồng" => {
                    let mut value = block + group + digit;
                    while words.get(index) == Some(&"tỷ") {
                        value *= 1_000_000_000;
                        index += 1;
                    }
                    total += value;
                    (block, group, digit) = (0, 0, 0);
                    if words.get(index) != Some(&"đồng") {
                        continue;
                    }
                }
                word => {
                    digit = match word {
                        "mốt" => 1,
                        "tư" => 4,
                        "lăm" => 5,
                        _ => DIGITS.iter().position(|d| *d == word).unwrap() as u128,
                    }
                }
            }
            index += 1;
        }
        total
    }

    #[test]
    fn every_reading_can_be_read_back() {
        for amount in 0..20_000 {
            assert_eq!(value_of(&read_vnd_amount(amount)), amount);
        }
        // Bước nhân lẻ để các chữ số trải khắp mọi độ dài tới hết u128.
        let mut amount = 7_u128;
        while let Some(next) = amount.checked_mul(3) {
            assert_eq!(value_of(&read_vnd_amount(amount)), amount);
            amount = next + 1;
        }
        assert_eq!(value_of(&read_vnd_amount(u128::MAX)), u128::MAX);
    }

    #[test]
    fn parses_accepted_forms() {
        let cases: &[(&str, u128)] = &[
            ("1200000", 1_200_000),
            ("1000", 1_000),
            ("1.200.000", 1_200_000),
            ("1.200", 1_200),
            ("1,200,000đ", 1_200_000),
            ("1 200 000 VND", 1_200_000),
            ("1\u{A0}200\u{A0}000 ₫", 1_200_000),
            ("1200000 vnd", 1_200_000),
            ("1.200.000 VNĐ", 1_200_000),
            ("1.200.000 Ðồng", 1_200_000),
            ("1.200.000 đồng".nfd().collect::<String>().leak(), 1_200_000),
            ("₫1.200.000", 1_200_000),
            ("VND 1,200,000", 1_200_000),
            ("  1.200.000  ", 1_200_000),
            ("1.200.000,00", 1_200_000),
            ("1,200,000.00 VND", 1_200_000),
            ("1.000.000.000", 1_000_000_000),
            ("10.100.200.150đ", 10_100_200_150),
            ("0đ", 0),
            ("500đ", 500),
            ("500k", 500_000),
            ("500K", 500_000),
            ("50 nghìn", 50_000),
            ("50 ngàn đồng", 50_000),
            ("1,5k", 1_500),
            ("1k5", 1_500),
            ("1tr2", 1_200_000),
            ("1TR2", 1_200_000),
            ("1tr250", 1_250_000),
            ("2tr050", 2_050_000),
            ("1tr200k", 1_200_000),
            ("1,5 triệu", 1_500_000),
            ("1.5 triệu đồng", 1_500_000),
            ("0,5 triệu", 500_000),
            ("0,125 tỷ", 125_000_000),
            ("1.200.000 triệu", 1_200_000_000_000),
            ("2 tỷ", 2_000_000_000),
            ("2 tỉ", 2_000_000_000),
            ("1tỷ2", 1_200_000_000),
            ("1 tỷ 200 triệu", 1_200_000_000),
            ("1 tỷ 2tr5", 1_002_500_000),
            ("1 tỷ 200 triệu 500 nghìn đồng", 1_200_500_000),
            ("5 nghìn tỷ", 5_000_000_000_000),
            ("2 tỷ tỷ", 2_000_000_000_000_000_000),
            ("340282366920938463463374607431768211455", u128::MAX),
        ];
        for &(input, amount) in cases {
            assert_eq!(parse_amount(input), Some(amount), "{input:?}");
        }
    }

    #[test]
    fn rejects_ambiguous_or_malformed_input() {
        let too_long = "9".repeat(4096);
        let cases = [
            "",
            "   ",
            "đ",
            "k",
            "triệu",
            "đồng",
            "abc",
            // Số trần quá ngắn.
            "0",
            "7",
            "365",
            // Tách nhóm sai.
            "1.20.000",
            "1.20.000đ",
            "1.2000",
            "1234.567",
            "1.200,000",
            "1 200.000",
            "1..200",
            "1  200",
            ".200",
            "1.200.",
            "1.5",
            "1,5",
            "1.5đ",
            "1200000.00",
            // Số điện thoại, mã số.
            "0912345678",
            "0912 345 678",
            "0912.345.678",
            "0912345678đ",
            "+84912345678",
            "1900 1234",
            // Ngày tháng, giờ, IP, phiên bản.
            "25/12/2026",
            "25.12.2026",
            "2026-12-25",
            "2026.12.25",
            "12:30",
            "192.168.1.1",
            "10.100.200.150",
            "1.2.3",
            // Đơn vị không rõ nghĩa.
            "1.500 triệu",
            "1,500 tỷ",
            "30d",
            "5m",
            "1,2345k",
            "1tr2345",
            "1,5tr2",
            "05k",
            "1 triệu 2",
            "1,5 tỷ 200 triệu",
            "1 triệu 2 tỷ",
            "1 tỷ 1200 triệu",
            "2 triệu triệu",
            "500k/tháng",
            // Dấu, ký hiệu và biểu thức.
            "-500000",
            "₫500000đ",
            "1000 USD",
            "1000+2000",
            "１２００００",
            // Tràn u128.
            "340282366920938463463374607431768211456",
            "999999999999999999999999999999999999999 tỷ",
            too_long.as_str(),
        ];
        for input in cases {
            assert_eq!(parse_amount(input), None, "{input:?}");
        }
    }
}
