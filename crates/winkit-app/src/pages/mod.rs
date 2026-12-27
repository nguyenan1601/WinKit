//! Mỗi trang của cửa sổ chính có một mô-đun view model riêng.

pub mod disk_radar;
pub mod lan_drop;
pub mod quick_hub;
pub mod settings;

use winkit_core::ViewId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    QuickHub,
    DiskRadar,
    LanDrop,
    Settings,
}

impl View {
    /// `None` khi plugin trỏ tới một trang mà bản này chưa có.
    pub fn from_id(id: ViewId) -> Option<Self> {
        match id {
            quick_hub::VIEW_ID => Some(Self::QuickHub),
            disk_radar::VIEW_ID => Some(Self::DiskRadar),
            lan_drop::VIEW_ID => Some(Self::LanDrop),
            settings::VIEW_ID => Some(Self::Settings),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contract_view_ids_resolve_and_unknown_ones_do_not() {
        assert_eq!(View::from_id("quick-hub"), Some(View::QuickHub));
        assert_eq!(View::from_id("disk-radar"), Some(View::DiskRadar));
        assert_eq!(View::from_id("lan-drop"), Some(View::LanDrop));
        assert_eq!(View::from_id("settings"), Some(View::Settings));
        assert_eq!(View::from_id("treemap"), None);
    }
}
