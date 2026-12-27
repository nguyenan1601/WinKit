//! Phím nóng toàn cục đổi được lúc chạy.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, ERROR_NOT_ENOUGH_QUOTA, HWND};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
};

use crate::error::error_code;
use crate::util::lock;
use crate::{MessageLoop, WinBridgeError};

/// Tập phím bổ trợ. Giá trị bit trùng với `MOD_*` của Win32.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Modifiers(u32);

impl Modifiers {
    pub const ALT: Self = Self(0x1);
    pub const CTRL: Self = Self(0x2);
    pub const SHIFT: Self = Self(0x4);
    pub const WIN: Self = Self(0x8);

    pub const fn empty() -> Self {
        Self(0)
    }

    /// `true` nếu có đủ mọi phím trong `other`.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl std::ops::BitOr for Modifiers {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl std::ops::BitOrAssign for Modifiers {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

/// Mã phím ảo (`VK_*`) của Win32.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VirtualKey(pub u16);

const VK_F1: u16 = 0x70;
const VK_F12: u16 = 0x7B;
const VK_NUMPAD0: u16 = 0x60;

/// Tên chuẩn đứng trước, bí danh đứng sau; `Display` lấy tên đầu tiên khớp mã phím.
/// Ký hiệu dấu câu theo bố cục bàn phím US.
const KEY_NAMES: &[(&str, u16)] = &[
    ("Space", 0x20),
    ("Tab", 0x09),
    ("Enter", 0x0D),
    ("Return", 0x0D),
    ("Esc", 0x1B),
    ("Escape", 0x1B),
    ("Backspace", 0x08),
    ("Insert", 0x2D),
    ("Ins", 0x2D),
    ("Delete", 0x2E),
    ("Del", 0x2E),
    ("Home", 0x24),
    ("End", 0x23),
    ("PageUp", 0x21),
    ("PgUp", 0x21),
    ("PageDown", 0x22),
    ("PgDn", 0x22),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("PrintScreen", 0x2C),
    ("Pause", 0x13),
    ("NumpadMultiply", 0x6A),
    ("NumpadAdd", 0x6B),
    ("NumpadSubtract", 0x6D),
    ("NumpadDecimal", 0x6E),
    ("NumpadDivide", 0x6F),
    (";", 0xBA),
    ("=", 0xBB),
    ("Plus", 0xBB),
    (",", 0xBC),
    ("-", 0xBD),
    (".", 0xBE),
    ("/", 0xBF),
    ("`", 0xC0),
    ("[", 0xDB),
    ("\\", 0xDC),
    ("]", 0xDD),
    ("'", 0xDE),
];

impl VirtualKey {
    fn parse(text: &str) -> Option<Self> {
        let upper = text.to_ascii_uppercase();
        if let [byte] = upper.as_bytes()
            && byte.is_ascii_alphanumeric()
        {
            return Some(Self(u16::from(*byte)));
        }
        if let Some((_, code)) = KEY_NAMES
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(text))
        {
            return Some(Self(*code));
        }
        let number = |prefix: &str| {
            upper
                .strip_prefix(prefix)
                .filter(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|rest| rest.parse::<u16>().ok())
        };
        if let Some(n @ 1..=24) = number("F") {
            return Some(Self(VK_F1 + n - 1));
        }
        if let Some(n @ 0..=9) = number("NUMPAD") {
            return Some(Self(VK_NUMPAD0 + n));
        }
        // Dạng dự phòng cho phím không có tên, để `Display` luôn đọc ngược lại được.
        upper
            .strip_prefix("VK_0X")
            .and_then(|hex| u16::from_str_radix(hex, 16).ok())
            .map(Self)
    }

    fn is_modifier(self) -> bool {
        // SHIFT/CTRL/ALT chung, LWIN/RWIN, và các bản trái/phải.
        matches!(self.0, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
    }
}

impl fmt::Display for VirtualKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.0;
        match code {
            0x30..=0x39 | 0x41..=0x5A => write!(f, "{}", code as u8 as char),
            VK_F1..=0x87 => write!(f, "F{}", code - VK_F1 + 1),
            VK_NUMPAD0..=0x69 => write!(f, "Numpad{}", code - VK_NUMPAD0),
            _ => match KEY_NAMES.iter().find(|(_, c)| *c == code) {
                Some((name, _)) => f.write_str(name),
                None => write!(f, "VK_0x{code:02X}"),
            },
        }
    }
}

/// Tổ hợp phím nóng đã kiểm tra hợp lệ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HotkeySpec {
    pub modifiers: Modifiers,
    pub key: VirtualKey,
}

impl HotkeySpec {
    pub fn new(modifiers: Modifiers, key: VirtualKey) -> Result<Self, WinBridgeError> {
        let spec = Self { modifiers, key };
        spec.validate()?;
        Ok(spec)
    }

    fn validate(self) -> Result<(), WinBridgeError> {
        let reason = if self.modifiers.is_empty() {
            "cần ít nhất một phím Ctrl, Alt, Shift hoặc Win"
        } else if self.key.0 == VK_F12 {
            "Windows dành riêng F12 cho trình gỡ lỗi"
        } else if self.key.is_modifier() {
            "thiếu phím chính"
        } else if !(0x08..=0xFE).contains(&self.key.0) {
            "mã phím nằm ngoài phạm vi cho phép"
        } else {
            return Ok(());
        };
        Err(WinBridgeError::InvalidHotkey(reason.into()))
    }
}

impl FromStr for HotkeySpec {
    type Err = WinBridgeError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let invalid = |reason: String| WinBridgeError::InvalidHotkey(reason);
        if text.trim().is_empty() {
            return Err(invalid("tổ hợp phím đang trống".into()));
        }
        let mut modifiers = Modifiers::empty();
        let mut key = None;
        for part in text.split('+').map(str::trim) {
            let modifier = match part.to_ascii_lowercase().as_str() {
                "" => return Err(invalid(format!("thừa dấu + trong \"{text}\""))),
                "ctrl" | "control" => Some(Modifiers::CTRL),
                "alt" => Some(Modifiers::ALT),
                "shift" => Some(Modifiers::SHIFT),
                "win" | "windows" | "super" => Some(Modifiers::WIN),
                _ => None,
            };
            if let Some(modifier) = modifier {
                if modifiers.contains(modifier) {
                    return Err(invalid(format!("phím {part} bị lặp lại")));
                }
                modifiers |= modifier;
            } else if key.is_some() {
                return Err(invalid("chỉ được có một phím chính".into()));
            } else {
                key = Some(
                    VirtualKey::parse(part)
                        .ok_or_else(|| invalid(format!("không nhận ra phím \"{part}\"")))?,
                );
            }
        }
        let key = key.ok_or_else(|| invalid("thiếu phím chính".into()))?;
        Self::new(modifiers, key)
    }
}

impl fmt::Display for HotkeySpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (modifier, name) in [
            (Modifiers::CTRL, "Ctrl"),
            (Modifiers::ALT, "Alt"),
            (Modifiers::SHIFT, "Shift"),
            (Modifiers::WIN, "Win"),
        ] {
            if self.modifiers.contains(modifier) {
                write!(f, "{name}+")?;
            }
        }
        self.key.fmt(f)
    }
}

/// Sự kiện phím nóng.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyEvent {
    Pressed { spec: HotkeySpec },
}

/// Phần chạm vào Win32, tách ra để kiểm thử được thứ tự đăng ký và hủy.
pub(crate) trait HotkeyBackend {
    fn register(&mut self, id: i32, spec: HotkeySpec) -> Result<(), WinBridgeError>;
    fn unregister(&mut self, id: i32) -> Result<(), WinBridgeError>;
}

/// Chỉ dùng trên luồng sở hữu `hwnd`: Windows gắn phím nóng với luồng đã đăng ký.
pub(crate) struct Win32Hotkeys {
    hwnd: HWND,
}

impl Win32Hotkeys {
    pub(crate) fn new(hwnd: HWND) -> Self {
        Self { hwnd }
    }
}

impl HotkeyBackend for Win32Hotkeys {
    fn register(&mut self, id: i32, spec: HotkeySpec) -> Result<(), WinBridgeError> {
        let modifiers = HOT_KEY_MODIFIERS(spec.modifiers.0) | MOD_NOREPEAT;
        // SAFETY: `hwnd` do luồng hiện tại tạo và còn sống khi LoopState còn sống.
        unsafe { RegisterHotKey(Some(self.hwnd), id, modifiers, u32::from(spec.key.0)) }.map_err(
            |error| {
                if error_code(&error) == ERROR_HOTKEY_ALREADY_REGISTERED.0 {
                    WinBridgeError::HotkeyAlreadyRegistered
                } else {
                    WinBridgeError::from_windows(&error, format!("đăng ký phím nóng {spec}"))
                }
            },
        )
    }

    fn unregister(&mut self, id: i32) -> Result<(), WinBridgeError> {
        // SAFETY: cùng cửa sổ và cùng luồng với lần đăng ký.
        unsafe { UnregisterHotKey(Some(self.hwnd), id) }
            .map_err(|e| WinBridgeError::from_windows(&e, "hủy phím nóng"))
    }
}

const MAX_HOTKEY_ID: i32 = 0xBFFF;
const EVENT_QUEUE: usize = 64;

struct Binding {
    active: Option<(i32, HotkeySpec)>,
    current: Arc<Mutex<Option<HotkeySpec>>>,
    events: SyncSender<HotkeyEvent>,
}

impl Binding {
    fn set(&mut self, active: Option<(i32, HotkeySpec)>) {
        self.active = active;
        *lock(&self.current) = active.map(|(_, spec)| spec);
    }
}

/// Bảng phím nóng của mọi [`HotkeyManager`] trên một luồng message.
pub(crate) struct HotkeyTable<B> {
    backend: B,
    next_id: i32,
    bindings: BTreeMap<u64, Binding>,
    /// ID mà Windows chưa chịu nhả; không được dùng lại.
    leaked: BTreeSet<i32>,
}

impl<B: HotkeyBackend> HotkeyTable<B> {
    pub(crate) fn new(backend: B) -> Self {
        Self {
            backend,
            next_id: 1,
            bindings: BTreeMap::new(),
            leaked: BTreeSet::new(),
        }
    }

    fn insert(&mut self, manager: u64, binding: Binding) {
        self.bindings.insert(manager, binding);
    }

    fn allocate_id(&mut self) -> Option<i32> {
        for _ in 0..MAX_HOTKEY_ID {
            let id = self.next_id;
            self.next_id = if id == MAX_HOTKEY_ID { 1 } else { id + 1 };
            let in_use = self.leaked.contains(&id)
                || self
                    .bindings
                    .values()
                    .any(|b| b.active.is_some_and(|(active, _)| active == id));
            if !in_use {
                return Some(id);
            }
        }
        None
    }

    fn rebind(&mut self, manager: u64, spec: HotkeySpec) -> Result<(), WinBridgeError> {
        let previous = self
            .bindings
            .get(&manager)
            .ok_or(WinBridgeError::LoopDisconnected)?
            .active;
        // Đăng ký lại đúng tổ hợp của chính mình sẽ bị Windows trả 1409.
        if previous.is_some_and(|(_, current)| current == spec) {
            return Ok(());
        }
        let id = self
            .allocate_id()
            .ok_or_else(|| WinBridgeError::from_code(ERROR_NOT_ENOUGH_QUOTA, "hết ID phím nóng"))?;
        // Đăng ký phím mới trước; thất bại thì phím cũ vẫn nguyên.
        self.backend.register(id, spec)?;
        if let Some((old_id, old_spec)) = previous
            && let Err(error) = self.backend.unregister(old_id)
        {
            tracing::warn!(%error, spec = %old_spec, "không hủy được phím nóng cũ");
            self.leaked.insert(old_id);
        }
        if let Some(binding) = self.bindings.get_mut(&manager) {
            binding.set(Some((id, spec)));
        }
        Ok(())
    }

    fn unregister(&mut self, manager: u64) -> Result<(), WinBridgeError> {
        let Some(binding) = self.bindings.get_mut(&manager) else {
            return Ok(());
        };
        if let Some((id, _)) = binding.active {
            self.backend.unregister(id)?;
            binding.set(None);
        }
        Ok(())
    }

    fn remove(&mut self, manager: u64) {
        if let Err(error) = self.unregister(manager) {
            tracing::warn!(%error, "không hủy được phím nóng");
            let active = self.bindings.get(&manager).and_then(|b| b.active);
            self.leaked.extend(active.map(|(id, _)| id));
        }
        self.bindings.remove(&manager);
    }

    /// Hủy tất cả trước khi cửa sổ bị hủy.
    pub(crate) fn clear(&mut self) {
        for mut binding in std::mem::take(&mut self.bindings).into_values() {
            if let Some((id, _)) = binding.active
                && let Err(error) = self.backend.unregister(id)
            {
                tracing::warn!(%error, "không hủy được phím nóng khi thoát");
            }
            binding.set(None);
        }
    }

    /// `WM_HOTKEY` của ID đã bị thay vẫn có thể còn trong hàng đợi; chỉ ID đang dùng mới được phát.
    pub(crate) fn on_hotkey(&self, id: usize) {
        for binding in self.bindings.values() {
            if let Some((active, spec)) = binding.active
                && usize::try_from(active) == Ok(id)
                && let Err(TrySendError::Full(_)) =
                    binding.events.try_send(HotkeyEvent::Pressed { spec })
            {
                tracing::warn!(%spec, "bỏ qua phím nóng vì hàng đợi sự kiện đã đầy");
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn active_ids(&self) -> Vec<i32> {
        self.bindings
            .values()
            .filter_map(|b| b.active.map(|(id, _)| id))
            .collect()
    }
}

/// Quản lý một phím nóng toàn cục. Drop sẽ hủy đăng ký.
#[derive(Debug)]
pub struct HotkeyManager {
    msg: Arc<MessageLoop>,
    id: u64,
    current: Arc<Mutex<Option<HotkeySpec>>>,
}

impl HotkeyManager {
    /// Chưa đăng ký phím nào cho tới lần [`rebind`](Self::rebind) đầu tiên.
    pub fn new(msg: &Arc<MessageLoop>) -> Result<(Self, Receiver<HotkeyEvent>), WinBridgeError> {
        static NEXT_MANAGER: AtomicU64 = AtomicU64::new(1);
        let id = NEXT_MANAGER.fetch_add(1, Ordering::Relaxed);
        let current = Arc::new(Mutex::new(None));
        let (events, receiver) = mpsc::sync_channel(EVENT_QUEUE);
        let binding = Binding {
            active: None,
            current: Arc::clone(&current),
            events,
        };
        msg.run(move |state| {
            state.hotkeys.insert(id, binding);
            Ok(())
        })?;
        let manager = Self {
            msg: Arc::clone(msg),
            id,
            current,
        };
        Ok((manager, receiver))
    }

    /// Đổi sang tổ hợp mới. Nếu lỗi, tổ hợp cũ vẫn hoạt động.
    pub fn rebind(&self, spec: HotkeySpec) -> Result<(), WinBridgeError> {
        // Các trường của HotkeySpec là công khai nên phải kiểm tra lại.
        spec.validate()?;
        let id = self.id;
        self.msg.run(move |state| state.hotkeys.rebind(id, spec))
    }

    /// Hủy phím nóng hiện tại; không làm gì nếu chưa đăng ký.
    pub fn unregister(&self) -> Result<(), WinBridgeError> {
        let id = self.id;
        self.msg.run(move |state| state.hotkeys.unregister(id))
    }

    /// Tổ hợp đang có hiệu lực; `None` nếu chưa đăng ký hoặc luồng Win32 đã dừng.
    pub fn current(&self) -> Option<HotkeySpec> {
        *lock(&self.current)
    }
}

impl Drop for HotkeyManager {
    fn drop(&mut self) {
        let id = self.id;
        // Luồng đã dừng thì mọi phím nóng cũng đã được hủy.
        let _ = self.msg.run(move |state| {
            state.hotkeys.remove(id);
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(text: &str) -> HotkeySpec {
        text.parse().unwrap()
    }

    fn reject(text: &str) -> String {
        match text.parse::<HotkeySpec>() {
            Err(WinBridgeError::InvalidHotkey(reason)) => reason,
            other => panic!("{text}: phải bị từ chối, nhận {other:?}"),
        }
    }

    #[test]
    fn parses_case_insensitively_and_prints_canonical_form() {
        for (input, canonical) in [
            ("Ctrl+Alt+K", "Ctrl+Alt+K"),
            ("alt+SPACE", "Alt+Space"),
            ("shift + ctrl + f8", "Ctrl+Shift+F8"),
            ("win+control+del", "Ctrl+Win+Delete"),
            ("Ctrl+plus", "Ctrl+="),
            ("Ctrl+numpad7", "Ctrl+Numpad7"),
        ] {
            assert_eq!(spec(input).to_string(), canonical);
        }
        assert_eq!(spec("Ctrl+Alt+K").key, VirtualKey(0x4B));
        assert_eq!(spec("Alt+F24").key, VirtualKey(0x87));
    }

    #[test]
    fn every_valid_key_round_trips() {
        let mut valid = 0;
        for code in 0..=u16::MAX {
            if let Ok(original) = HotkeySpec::new(Modifiers::CTRL, VirtualKey(code)) {
                assert_eq!(spec(&original.to_string()), original, "{original}");
                valid += 1;
            }
        }
        assert!(valid > 200, "chỉ có {valid} phím hợp lệ");
    }

    #[test]
    fn rejects_invalid_combinations() {
        reject("");
        reject("   ");
        reject("K");
        reject("Ctrl+Alt");
        reject("Ctrl+");
        reject("Ctrl+Ctrl+K");
        reject("Ctrl+K+L");
        reject("Ctrl+F25");
        reject("Ctrl+F0");
        reject("Ctrl+Phím");
        assert!(reject("Ctrl+Alt+F12").contains("F12"));
        for key in [0x00, 0x07, 0x10, 0x5B, 0xA2, 0xFF, 0x141] {
            assert!(HotkeySpec::new(Modifiers::CTRL, VirtualKey(key)).is_err());
        }
        assert!(HotkeySpec::new(Modifiers::empty(), VirtualKey(0x4B)).is_err());
    }

    #[derive(Default)]
    struct FakeBackend {
        log: Vec<String>,
        taken: Vec<HotkeySpec>,
        fail_unregister: bool,
    }

    impl HotkeyBackend for FakeBackend {
        fn register(&mut self, id: i32, spec: HotkeySpec) -> Result<(), WinBridgeError> {
            self.log.push(format!("+{id} {spec}"));
            if self.taken.contains(&spec) {
                return Err(WinBridgeError::HotkeyAlreadyRegistered);
            }
            Ok(())
        }
        fn unregister(&mut self, id: i32) -> Result<(), WinBridgeError> {
            self.log.push(format!("-{id}"));
            if self.fail_unregister {
                return Err(WinBridgeError::LoopDisconnected);
            }
            Ok(())
        }
    }

    type Current = Arc<Mutex<Option<HotkeySpec>>>;

    fn table() -> (HotkeyTable<FakeBackend>, Current, Receiver<HotkeyEvent>) {
        let mut table = HotkeyTable::new(FakeBackend::default());
        let (current, events) = add(&mut table, 1);
        (table, current, events)
    }

    fn add(table: &mut HotkeyTable<FakeBackend>, id: u64) -> (Current, Receiver<HotkeyEvent>) {
        let current = Current::default();
        let (events, receiver) = mpsc::sync_channel(2);
        let binding = Binding {
            active: None,
            current: Arc::clone(&current),
            events,
        };
        table.insert(id, binding);
        (current, receiver)
    }

    #[test]
    fn rebind_registers_new_before_removing_old_with_fresh_id() {
        let (mut table, current, _events) = table();
        table.rebind(1, spec("Ctrl+A")).unwrap();
        table.rebind(1, spec("Ctrl+A")).unwrap();
        table.rebind(1, spec("Ctrl+B")).unwrap();
        assert_eq!(table.backend.log, ["+1 Ctrl+A", "+2 Ctrl+B", "-1"]);
        assert_eq!(*lock(&current), Some(spec("Ctrl+B")));
    }

    #[test]
    fn failed_rebind_keeps_old_hotkey_active() {
        let (mut table, current, events) = table();
        table.rebind(1, spec("Ctrl+A")).unwrap();
        table.backend.taken.push(spec("Alt+Space"));
        assert_eq!(
            table.rebind(1, spec("Alt+Space")),
            Err(WinBridgeError::HotkeyAlreadyRegistered)
        );
        assert_eq!(table.backend.log, ["+1 Ctrl+A", "+2 Alt+Space"]);
        assert_eq!(*lock(&current), Some(spec("Ctrl+A")));
        table.on_hotkey(1);
        let expected = HotkeyEvent::Pressed {
            spec: spec("Ctrl+A"),
        };
        assert_eq!(events.try_recv(), Ok(expected));
    }

    #[test]
    fn stale_ids_are_ignored_and_events_go_to_their_owner() {
        let (mut table, _current, events) = table();
        let (_other_current, other_events) = add(&mut table, 2);
        table.rebind(1, spec("Ctrl+A")).unwrap();
        table.rebind(1, spec("Ctrl+B")).unwrap();
        table.rebind(2, spec("Ctrl+C")).unwrap();
        table.on_hotkey(1);
        table.on_hotkey(usize::MAX);
        assert!(events.try_recv().is_err());
        table.on_hotkey(3);
        assert!(events.try_recv().is_err());
        assert!(other_events.try_recv().is_ok());
    }

    #[test]
    fn ids_wrap_within_range_and_skip_busy_or_leaked() {
        let (mut table, _current, _events) = table();
        table.rebind(1, spec("Ctrl+A")).unwrap();
        table.backend.fail_unregister = true;
        table.rebind(1, spec("Ctrl+B")).unwrap();
        assert!(table.leaked.contains(&1));
        table.backend.fail_unregister = false;
        table.next_id = MAX_HOTKEY_ID;
        table.rebind(1, spec("Ctrl+C")).unwrap();
        assert_eq!(table.active_ids(), [MAX_HOTKEY_ID]);
        add(&mut table, 2);
        table.rebind(2, spec("Ctrl+D")).unwrap();
        // 1 còn kẹt nên bỏ qua; 2 đã được trả lại.
        assert_eq!(table.active_ids(), [MAX_HOTKEY_ID, 2]);
    }

    #[test]
    fn clear_and_remove_release_everything() {
        let (mut table, current, _events) = table();
        let (other, _other_events) = add(&mut table, 2);
        table.rebind(1, spec("Ctrl+A")).unwrap();
        table.rebind(2, spec("Ctrl+B")).unwrap();
        table.remove(1);
        assert_eq!(*lock(&current), None);
        table.clear();
        assert_eq!(*lock(&other), None);
        assert_eq!(table.backend.log[2..], ["-1", "-2"]);
        // Sau khi dọn, lệnh muộn phải báo ngắt kết nối thay vì đăng ký vào hư không.
        assert_eq!(
            table.rebind(2, spec("Ctrl+B")),
            Err(WinBridgeError::LoopDisconnected)
        );
    }
}
