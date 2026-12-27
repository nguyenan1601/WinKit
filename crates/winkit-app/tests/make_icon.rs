//! Sinh lại biểu tượng ứng dụng từ `assets/icon.svg`:
//!
//! ```text
//! cargo test -p winkit-app --test make_icon -- --ignored
//! ```

mod support;

use std::path::Path;

use slint::platform::WindowEvent;
use slint::{ComponentHandle, Image, PhysicalSize};
use support::on_ui_thread;
use winkit_app::ui::IconArtwork;

/// Các cỡ Windows dùng cho khay, thanh tác vụ, Alt+Tab và Explorer ở mọi tỉ lệ thường gặp.
const SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

#[test]
#[ignore = "ghi đè tệp trong assets, chỉ chạy khi đổi icon.svg"]
fn regenerate_icons() {
    on_ui_thread(|| {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let images: Vec<_> = SIZES.map(|size| (size, render(size))).into();
        for (size, png) in &images {
            if matches!(size, 32 | 64) {
                std::fs::write(assets.join(format!("icon-{size}.png")), png).unwrap();
            }
        }
        std::fs::write(assets.join("winkit.ico"), ico(&images)).unwrap();
    });
}

fn render(size: u32) -> Vec<u8> {
    let artwork = IconArtwork::new().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icon.svg");
    artwork.set_artwork(Image::load_from_path(&source).unwrap());
    artwork.show().unwrap();
    let window = artwork.window();
    window.set_size(PhysicalSize::new(size, size));
    window.dispatch_event(WindowEvent::Resized {
        size: window.size().to_logical(1.0),
    });
    let image = window.take_snapshot().unwrap();
    assert_eq!((image.width(), image.height()), (size, size));
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, size, size);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_compression(png::Compression::High);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(image.as_bytes())
        .unwrap();
    artwork.hide().unwrap();
    png
}

/// Định dạng ICO với từng ảnh là một PNG, đọc được từ Windows Vista.
fn ico(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
    const HEADER: usize = 6;
    const ENTRY: usize = 16;
    let mut file = Vec::new();
    file.extend([0, 0, 1, 0]);
    file.extend((images.len() as u16).to_le_bytes());
    let mut offset = HEADER + ENTRY * images.len();
    for (size, png) in images {
        // Cạnh 256 được ghi là 0.
        let side = u8::try_from(*size).unwrap_or(0);
        file.extend([side, side, 0, 0]);
        file.extend(1u16.to_le_bytes());
        file.extend(32u16.to_le_bytes());
        file.extend((png.len() as u32).to_le_bytes());
        file.extend((offset as u32).to_le_bytes());
        offset += png.len();
    }
    for (_, png) in images {
        file.extend(png);
    }
    file
}
