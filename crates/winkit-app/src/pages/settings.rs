//! Trang "Plugin & Cài đặt": ghi phím gọi nhanh và địa chỉ LAN.

use winkit_win::{AdapterKind, HotkeySpec, LanInterface};

use crate::hotkey::{self, Advice, Capture, HeldModifiers};

pub const VIEW_ID: &str = "settings";

/// Thông báo hiện ngay dưới mục phím gọi nhanh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyNotice {
    Changed(String),
    Problem(Advice),
}

/// Trạng thái của ô ghi phím.
#[derive(Debug, Default)]
pub struct HotkeyRecorder {
    recording: bool,
    holding: Vec<&'static str>,
    notice: Option<HotkeyNotice>,
}

impl HotkeyRecorder {
    pub fn start(&mut self) {
        self.recording = true;
        self.holding.clear();
        self.notice = None;
    }

    pub fn cancel(&mut self) {
        self.recording = false;
        self.holding.clear();
        self.notice = None;
    }

    pub fn is_recording(&self) -> bool {
        self.recording
    }

    pub fn holding(&self) -> &[&'static str] {
        &self.holding
    }

    pub fn notice(&self) -> Option<&HotkeyNotice> {
        self.notice.as_ref()
    }

    /// Nhận một sự kiện phím. Trả về tổ hợp cần đăng ký khi người dùng đã nhấn đủ.
    pub fn key(&mut self, text: &str, held: HeldModifiers, pressed: bool) -> Option<HotkeySpec> {
        if !self.recording {
            return None;
        }
        match hotkey::capture(text, held, pressed) {
            Capture::Holding(names) => {
                self.holding = names;
                None
            }
            Capture::Cancelled => {
                self.cancel();
                None
            }
            Capture::Rejected(advice) => {
                self.holding.clear();
                self.notice = Some(HotkeyNotice::Problem(advice));
                None
            }
            Capture::Complete(spec) => Some(spec),
        }
    }

    /// Cửa sổ mất tiêu điểm giữa lúc đang giữ phím: tổ hợp đã bị ứng dụng khác nhận mất.
    pub fn focus_lost(&mut self) {
        if !self.recording {
            return;
        }
        let interrupted = !self.holding.is_empty();
        self.cancel();
        if interrupted {
            self.problem(Advice {
                message: "WinKit chưa nhận được tổ hợp phím".into(),
                hint: "Có thể một ứng dụng khác đã giữ tổ hợp đó và vừa mở lên. Bấm “Đổi phím” để thử tổ hợp khác.".into(),
            });
        }
    }

    /// Kết quả đăng ký. Khi thất bại, ô ghi vẫn mở để thử ngay tổ hợp khác.
    pub fn registered(&mut self, combination: &str, result: Result<(), Advice>) {
        self.holding.clear();
        match result {
            Ok(()) => {
                self.recording = false;
                self.notice = Some(HotkeyNotice::Changed(format!(
                    "Đã đổi. Nhấn {} để mở Quick Hub.",
                    hotkey::display(combination)
                )));
            }
            Err(advice) => self.problem(advice),
        }
    }

    pub fn problem(&mut self, advice: Advice) {
        self.notice = Some(HotkeyNotice::Problem(advice));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub address: String,
    pub kind: &'static str,
    pub adapter: String,
    /// Thiết bị khác trong mạng có khả năng kết nối tới địa chỉ này.
    pub usable: bool,
}

pub fn addresses(interfaces: &[LanInterface]) -> Vec<Address> {
    interfaces
        .iter()
        .map(|interface| {
            let (kind, usable) = match interface.kind {
                AdapterKind::MobileHotspot => ("Điểm phát sóng di động của máy này", true),
                AdapterKind::LanWithGateway => ("Mạng đang dùng", true),
                AdapterKind::LanNoGateway => ("Mạng nội bộ, không ra Internet", true),
                AdapterKind::VirtualOrTunnel => ("Mạng ảo hoặc VPN", false),
                AdapterKind::LinkLocalOnly => ("Chưa được bộ định tuyến cấp địa chỉ", false),
            };
            let adapter =
                if interface.description.is_empty() || interface.description == interface.name {
                    interface.name.clone()
                } else {
                    format!("{}, {}", interface.name, interface.description)
                };
            Address {
                address: interface.ipv4.to_string(),
                kind,
                adapter,
                usable,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use slint::platform::Key;

    use super::*;

    const ALT: HeldModifiers = HeldModifiers {
        control: false,
        alt: true,
        shift: false,
        meta: false,
    };

    fn alt() -> String {
        char::from(Key::Alt).to_string()
    }

    #[test]
    fn failed_registration_keeps_recording_and_explains() {
        let mut recorder = HotkeyRecorder::default();
        recorder.start();
        recorder.key(&alt(), ALT, true);
        assert_eq!(recorder.holding(), ["Alt"]);
        let spec = recorder.key(" ", ALT, true).unwrap();
        assert_eq!(spec.to_string(), "Alt+Space");
        let advice = Advice {
            message: "bận".into(),
            hint: String::new(),
        };
        recorder.registered("Alt+Space", Err(advice.clone()));
        assert!(recorder.is_recording());
        assert!(recorder.holding().is_empty());
        assert_eq!(recorder.notice(), Some(&HotkeyNotice::Problem(advice)));
    }

    #[test]
    fn success_closes_the_recorder_and_names_the_new_key() {
        let mut recorder = HotkeyRecorder::default();
        recorder.start();
        recorder.registered("Ctrl+Alt+K", Ok(()));
        assert!(!recorder.is_recording());
        assert!(
            matches!(recorder.notice(), Some(HotkeyNotice::Changed(text)) if text.contains("Ctrl + Alt + K"))
        );
    }

    #[test]
    fn losing_focus_while_holding_keys_points_at_the_other_app() {
        let mut recorder = HotkeyRecorder::default();
        recorder.start();
        recorder.key(&alt(), ALT, true);
        recorder.focus_lost();
        assert!(!recorder.is_recording());
        assert!(matches!(recorder.notice(), Some(HotkeyNotice::Problem(_))));

        recorder.start();
        recorder.focus_lost();
        assert_eq!(
            recorder.notice(),
            None,
            "chỉ chuyển cửa sổ thì không báo gì"
        );
    }

    #[test]
    fn keys_are_ignored_when_not_recording() {
        let mut recorder = HotkeyRecorder::default();
        assert_eq!(recorder.key(" ", ALT, true), None);
    }

    #[test]
    fn addresses_explain_which_one_other_devices_can_use() {
        let interface = |kind, name: &str, description: &str| LanInterface {
            if_index: 1,
            name: name.into(),
            description: description.into(),
            ipv4: [192, 168, 1, 24].into(),
            prefix_len: 24,
            metric: 1,
            has_default_gateway: true,
            kind,
        };
        let rows = addresses(&[
            interface(AdapterKind::LanWithGateway, "Wi-Fi", "Intel AX201"),
            interface(AdapterKind::VirtualOrTunnel, "vEthernet", ""),
        ]);
        assert_eq!(rows[0].address, "192.168.1.24");
        assert_eq!(rows[0].adapter, "Wi-Fi, Intel AX201");
        assert!(rows[0].usable);
        assert_eq!(rows[1].adapter, "vEthernet");
        assert!(!rows[1].usable);
    }
}
