//! Plugin mẫu của WinKit: `VietText`.
//!
//! Hai nhóm chức năng, đều thuần bộ nhớ:
//! - đọc số tiền đồng thành chữ ([`parse_amount`], [`read_vnd_amount`]);
//! - chuyển văn bản VNI-Windows và TCVN3 (ABC) sang Unicode dựng sẵn
//!   ([`convert_vni_to_unicode`], [`convert_tcvn3_to_unicode`], [`detect_legacy_encoding`]).
//!
//! [`VietTextPlugin`] gắn các hàm trên vào hợp đồng plugin của `winkit-core`.
#![deny(clippy::unwrap_used, clippy::expect_used)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod legacy;
mod money;
mod plugin;
mod syllable;

pub use legacy::{
    LegacyEncoding, convert_tcvn3_to_unicode, convert_vni_to_unicode, detect_legacy_encoding,
};
pub use money::{parse_amount, read_vnd_amount};
pub use plugin::VietTextPlugin;
