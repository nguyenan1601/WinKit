//! Ghi tổ hợp phím mới và kiểm tra tổ hợp đó có dùng làm phím gọi nhanh được không.

use slint::platform::Key;
use winkit_win::{HotkeySpec, Modifiers, WinBridgeError};

/// Các tổ hợp gợi ý, cho cả trường hợp phím bị ứng dụng khác bắt trước khi tới WinKit.
pub const CHOICES: [&str; 4] = [
    "Ctrl+Alt+Space",
    "Alt+Space",
    "Ctrl+Shift+Space",
    "Ctrl+Alt+K",
];

/// Lời giải thích hiện ngay dưới ô ghi phím.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advice {
    pub message: String,
    pub hint: String,
}

impl Advice {
    fn new(message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            hint: hint.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HeldModifiers {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

impl HeldModifiers {
    fn names(self) -> Vec<&'static str> {
        [
            (self.control, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
            (self.meta, "Win"),
        ]
        .into_iter()
        .filter_map(|(held, name)| held.then_some(name))
        .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Capture {
    /// Mới có phím bổ trợ; hiển thị các phím đang giữ.
    Holding(Vec<&'static str>),
    Complete(HotkeySpec),
    Rejected(Advice),
    Cancelled,
}

/// Diễn giải một sự kiện phím từ Slint trong lúc đang ghi.
pub fn capture(text: &str, mut held: HeldModifiers, pressed: bool) -> Capture {
    let mut characters = text.chars();
    let (Some(key), None) = (characters.next(), characters.next()) else {
        return Capture::Holding(held.names());
    };
    if set_modifier(&mut held, key, pressed) || !pressed {
        return Capture::Holding(held.names());
    }
    let modifiers = held.names();
    if key == char::from(Key::Escape) && modifiers.is_empty() {
        return Capture::Cancelled;
    }
    let Some(name) = key_name(key) else {
        return Capture::Rejected(Advice::new(
            "Phím này không dùng làm phím gọi nhanh được",
            "Hãy kết hợp Ctrl, Alt hoặc Win với chữ cái, số, phím cách hoặc F1 đến F11.",
        ));
    };
    let combination = modifiers
        .iter()
        .copied()
        .chain([name.as_str()])
        .collect::<Vec<_>>()
        .join("+");
    match check(&combination) {
        Ok(spec) => Capture::Complete(spec),
        Err(advice) => Capture::Rejected(advice),
    }
}

/// Đọc và kiểm tra một tổ hợp ở dạng chữ, ví dụ `Ctrl+Alt+K`.
pub fn check(combination: &str) -> Result<HotkeySpec, Advice> {
    let spec: HotkeySpec = combination.parse().map_err(|error| match error {
        WinBridgeError::InvalidHotkey(reason) => Advice::new(
            format!("Không dùng được {}", display(combination)),
            format!("Lý do: {reason}."),
        ),
        other => failure(combination, &other),
    })?;
    let name = display(&spec.to_string());
    let only = |modifier: Modifiers| spec.modifiers == modifier;
    // 0x30..=0x5A: chữ số và chữ cái; 0x70..=0x87: F1..F24.
    let is_character = matches!(spec.key.0, 0x20 | 0x30..=0x5A | 0xBA..=0xDE);
    if only(Modifiers::SHIFT) && !matches!(spec.key.0, 0x70..=0x87) {
        return Err(Advice::new(
            format!("{name} cần thêm một phím nữa"),
            "Shift một mình được dùng khi gõ chữ. Hãy thêm Ctrl, Alt hoặc Win.",
        ));
    }
    if only(Modifiers::CTRL) && is_character && spec.key.0 != 0x20 {
        return Err(Advice::new(
            format!("{name} đã được dùng trong hầu hết ứng dụng"),
            format!(
                "Thêm Alt hoặc Shift, ví dụ {}.",
                display(&format!("Ctrl+Alt+{}", spec.key))
            ),
        ));
    }
    let reserved = matches!(
        spec.to_string().as_str(),
        "Alt+Tab" | "Alt+F4" | "Alt+Esc" | "Ctrl+Esc" | "Win+L" | "Ctrl+Alt+Delete" | "Win+Tab"
    );
    if reserved {
        return Err(Advice::new(
            format!("Windows giữ riêng {name}"),
            "Hãy chọn một tổ hợp khác, ví dụ Ctrl + Alt + K.",
        ));
    }
    Ok(spec)
}

/// Lời giải thích khi Windows từ chối đăng ký tổ hợp.
pub fn failure(combination: &str, error: &WinBridgeError) -> Advice {
    let name = display(combination);
    match error {
        WinBridgeError::HotkeyAlreadyRegistered if combination == "Alt+Space" => Advice::new(
            format!("{name} đang thuộc về ứng dụng khác"),
            "Thường là PowerToys Run hoặc Copilot. Đổi phím trong ứng dụng đó, hoặc chọn tổ hợp khác ở đây.",
        ),
        WinBridgeError::HotkeyAlreadyRegistered => Advice::new(
            format!("{name} đang thuộc về ứng dụng khác"),
            "Hãy chọn tổ hợp khác, hoặc tắt phím này trong ứng dụng kia rồi thử lại.",
        ),
        error => {
            tracing::warn!(%error, combination, "không đăng ký được phím gọi nhanh");
            Advice::new(
                format!("Windows không nhận {name}"),
                "Hãy thử tổ hợp khác. Nếu vẫn không được, khởi động lại WinKit.",
            )
        }
    }
}

/// `Ctrl+Alt+K` → `["Ctrl", "Alt", "K"]`.
pub fn key_names(combination: &str) -> Vec<String> {
    combination.split('+').map(str::to_owned).collect()
}

/// `Ctrl+Alt+K` → `Ctrl + Alt + K`.
pub fn display(combination: &str) -> String {
    key_names(combination).join(" + ")
}

/// Cập nhật `held` nếu `key` là phím bổ trợ.
fn set_modifier(held: &mut HeldModifiers, key: char, pressed: bool) -> bool {
    let is = |candidates: &[Key]| candidates.iter().any(|k| char::from(*k) == key);
    let slot = if is(&[Key::Control, Key::ControlR]) {
        &mut held.control
    } else if is(&[Key::Alt, Key::AltGr]) {
        &mut held.alt
    } else if is(&[Key::Shift, Key::ShiftR]) {
        &mut held.shift
    } else if is(&[Key::Meta, Key::MetaR]) {
        &mut held.meta
    } else {
        return false;
    };
    *slot = pressed;
    true
}

/// Tên phím theo cách đọc của `HotkeySpec`.
fn key_name(key: char) -> Option<String> {
    const NAMED: [(Key, &str); 14] = [
        (Key::Space, "Space"),
        (Key::Tab, "Tab"),
        (Key::Backtab, "Tab"),
        (Key::Return, "Enter"),
        (Key::Escape, "Esc"),
        (Key::Backspace, "Backspace"),
        (Key::Insert, "Insert"),
        (Key::Delete, "Delete"),
        (Key::Home, "Home"),
        (Key::End, "End"),
        (Key::PageUp, "PageUp"),
        (Key::PageDown, "PageDown"),
        (Key::UpArrow, "Up"),
        (Key::DownArrow, "Down"),
    ];
    // Phím kèm Shift tới dưới dạng ký tự đã đổi; quy về phím gốc theo bố cục US.
    const SHIFTED: [(char, char); 21] = [
        ('!', '1'),
        ('@', '2'),
        ('#', '3'),
        ('$', '4'),
        ('%', '5'),
        ('^', '6'),
        ('&', '7'),
        ('*', '8'),
        ('(', '9'),
        (')', '0'),
        ('_', '-'),
        ('+', '='),
        ('{', '['),
        ('}', ']'),
        ('|', '\\'),
        (':', ';'),
        ('"', '\''),
        ('<', ','),
        ('>', '.'),
        ('?', '/'),
        ('~', '`'),
    ];
    if let Some((_, name)) = NAMED.iter().find(|(named, _)| char::from(*named) == key) {
        return Some((*name).to_owned());
    }
    if key == char::from(Key::LeftArrow) {
        return Some("Left".to_owned());
    }
    if key == char::from(Key::RightArrow) {
        return Some("Right".to_owned());
    }
    let first_function = u32::from(char::from(Key::F1));
    if let Some(index @ 0..24) = u32::from(key).checked_sub(first_function) {
        return Some(format!("F{}", index + 1));
    }
    let base = SHIFTED
        .iter()
        .find(|(shifted, _)| *shifted == key)
        .map_or(key, |(_, base)| *base);
    base.is_ascii_graphic()
        .then(|| base.to_ascii_uppercase().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL_ALT: HeldModifiers = HeldModifiers {
        control: true,
        alt: true,
        shift: false,
        meta: false,
    };

    fn text(key: Key) -> String {
        char::from(key).to_string()
    }

    fn completed(text: &str, held: HeldModifiers) -> String {
        match capture(text, held, true) {
            Capture::Complete(spec) => spec.to_string(),
            other => panic!("chưa thành tổ hợp: {other:?}"),
        }
    }

    #[test]
    fn modifiers_alone_only_show_what_is_held() {
        // Slint có thể báo phím bổ trợ trước hoặc sau khi cập nhật cờ của nó.
        let none = HeldModifiers::default();
        assert_eq!(
            capture(&text(Key::Control), none, true),
            Capture::Holding(vec!["Ctrl"])
        );
        assert_eq!(
            capture(&text(Key::Alt), CTRL_ALT, true),
            Capture::Holding(vec!["Ctrl", "Alt"])
        );
        assert_eq!(
            capture(&text(Key::Alt), CTRL_ALT, false),
            Capture::Holding(vec!["Ctrl"])
        );
    }

    #[test]
    fn letters_digits_space_and_function_keys_complete() {
        assert_eq!(completed("k", CTRL_ALT), "Ctrl+Alt+K");
        assert_eq!(completed(" ", CTRL_ALT), "Ctrl+Alt+Space");
        assert_eq!(completed(&text(Key::F8), CTRL_ALT), "Ctrl+Alt+F8");
        assert_eq!(completed(&text(Key::F24), CTRL_ALT), "Ctrl+Alt+F24");
        let ctrl_shift = HeldModifiers {
            control: true,
            shift: true,
            ..Default::default()
        };
        assert_eq!(completed("!", ctrl_shift), "Ctrl+Shift+1");
        assert_eq!(completed("+", ctrl_shift), "Ctrl+Shift+=");
    }

    #[test]
    fn escape_cancels_only_without_modifiers() {
        assert_eq!(
            capture(&text(Key::Escape), HeldModifiers::default(), true),
            Capture::Cancelled
        );
        assert_eq!(completed(&text(Key::Escape), CTRL_ALT), "Ctrl+Alt+Esc");
    }

    #[test]
    fn combinations_that_would_break_typing_are_rejected() {
        for combination in ["Shift+A", "Ctrl+C", "Ctrl+1", "K", "Alt+F4", "Ctrl+Alt+F12"] {
            assert!(check(combination).is_err(), "{combination}");
        }
        for combination in ["Shift+F8", "Ctrl+Space", "Alt+Space", "Win+Space"] {
            assert!(check(combination).is_ok(), "{combination}");
        }
    }

    #[test]
    fn rejection_suggests_a_working_alternative() {
        let advice = check("Ctrl+C").unwrap_err();
        assert!(advice.message.starts_with("Ctrl + C "));
        assert!(advice.hint.contains("Ctrl + Alt + C"));
    }

    #[test]
    fn alt_space_conflict_names_the_usual_owners() {
        let advice = failure("Alt+Space", &WinBridgeError::HotkeyAlreadyRegistered);
        assert!(advice.message.contains("Alt + Space"));
        assert!(advice.hint.contains("PowerToys") && advice.hint.contains("Copilot"));
        let other = failure("Ctrl+Alt+K", &WinBridgeError::HotkeyAlreadyRegistered);
        assert!(!other.hint.contains("PowerToys"));
    }

    #[test]
    fn every_choice_passes_the_check() {
        for choice in CHOICES {
            assert_eq!(check(choice).unwrap().to_string(), choice);
        }
    }

    #[test]
    fn vietnamese_letters_are_not_hotkeys() {
        assert!(matches!(capture("ế", CTRL_ALT, true), Capture::Rejected(_)));
    }
}
