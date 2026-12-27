//! Bảng màu phải đủ tương phản ở cả hai chế độ: chữ 4,5:1, viền điều khiển 3:1.

mod support;

use slint::{Color, Global};
use support::on_ui_thread;
use winkit_app::ui::{IconArtwork, Theme, ThemeMode};

fn luminance(color: Color) -> f64 {
    let channel = |value: u8| {
        let value = f64::from(value) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(color.red()) + 0.7152 * channel(color.green()) + 0.0722 * channel(color.blue())
}

fn contrast(first: Color, second: Color) -> f64 {
    let (first, second) = (luminance(first), luminance(second));
    (first.max(second) + 0.05) / (first.min(second) + 0.05)
}

#[test]
fn text_and_controls_are_legible_in_both_themes() {
    on_ui_thread(|| {
        let window = IconArtwork::new().unwrap();
        let theme = Theme::get(&window);
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            theme.set_mode(mode);
            let surfaces = [
                ("canvas", theme.get_canvas()),
                ("surface", theme.get_surface()),
                ("subtle", theme.get_subtle()),
                ("accent-soft", theme.get_accent_soft()),
            ];
            for (surface, background) in surfaces {
                for (name, color) in [
                    ("text", theme.get_text()),
                    ("text-secondary", theme.get_text_secondary()),
                    ("accent", theme.get_accent()),
                ] {
                    check(mode, name, color, surface, background, 4.5);
                }
            }
            let surface = theme.get_surface();
            for (name, color, background) in [
                ("success", theme.get_success(), surface),
                ("success", theme.get_success(), theme.get_canvas()),
                ("warning", theme.get_warning(), surface),
                ("warning", theme.get_warning(), theme.get_warning_soft()),
                ("danger", theme.get_danger(), surface),
                ("danger", theme.get_danger(), theme.get_danger_soft()),
                (
                    "text-secondary",
                    theme.get_text_secondary(),
                    theme.get_warning_soft(),
                ),
                (
                    "text-secondary",
                    theme.get_text_secondary(),
                    theme.get_danger_soft(),
                ),
                ("on-accent", theme.get_on_accent(), theme.get_accent()),
                ("on-accent", theme.get_on_accent(), theme.get_accent_hover()),
            ] {
                check(mode, name, color, "nền đi kèm", background, 4.5);
            }
            check(
                mode,
                "control-border",
                theme.get_control_border(),
                "surface",
                surface,
                3.0,
            );
        }
    });
}

fn check(mode: ThemeMode, name: &str, color: Color, on: &str, background: Color, minimum: f64) {
    let ratio = contrast(color, background);
    assert!(
        ratio >= minimum,
        "{name} trên {on} ({mode:?}) chỉ đạt {ratio:.2}:1, cần {minimum}:1"
    );
}
