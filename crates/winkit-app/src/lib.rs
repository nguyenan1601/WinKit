//! Ứng dụng WinKit: popup Quick Hub, cửa sổ chính và khay hệ thống.
//!
//! Trạng thái và quyết định nằm ở Rust ([`hub`], [`pages`], [`jobs`]); các tệp `.slint` chỉ vẽ.
//! [`app::App`] nối chúng với dịch vụ nền ([`services::Services`]) và Windows
//! ([`desktop::Desktop`]).
#![deny(clippy::unwrap_used, clippy::expect_used)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod app;
pub mod bridge;
pub mod desktop;
pub mod dispatch;
pub mod hotkey;
pub mod hub;
pub mod jobs;
pub mod pages;
pub mod services;
pub mod settings;

#[cfg(test)]
mod test_support;

/// Mã do Slint sinh ra từ `ui/app.slint`.
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub mod ui {
    slint::include_modules!();
}
