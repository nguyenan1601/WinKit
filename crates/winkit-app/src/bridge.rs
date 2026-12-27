//! Đổi kiểu của tầng Rust sang kiểu do `.slint` sinh ra.

use slint::{Model, VecModel};
use winkit_core::{ActionDescriptor, CommandItem, PluginManifest};

use crate::hub::{self, Command, Hint, HubState, Phase};
use crate::jobs::{JobLine, JobPhase};
use crate::pages::View;
use crate::pages::settings::Address;
use crate::settings::ThemePreference;
use crate::ui::{
    AddressRow, HubCommand, HubHint, HubPhase, HubRow, IconKind, JobRow, JobState, MainPage,
    PluginRow, ThemeMode,
};

/// Cập nhật `model` thành `rows` mà chỉ báo thay đổi ở những dòng khác nhau, để danh sách không
/// bị dựng lại (mất trạng thái rê chuột, vị trí cuộn) khi nội dung vẫn vậy.
pub fn sync_model<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    while model.row_count() > rows.len() {
        model.remove(model.row_count() - 1);
    }
    for (index, row) in rows.into_iter().enumerate() {
        match model.row_data(index) {
            Some(current) if current == row => {}
            Some(_) => model.set_row_data(index, row),
            None => model.push(row),
        }
    }
}

pub fn icon(key: &str) -> IconKind {
    match key {
        "money" => IconKind::Money,
        "text-convert" => IconKind::Letters,
        "copy" => IconKind::Copy,
        "disk" => IconKind::Disk,
        "lan" | "devices" => IconKind::Devices,
        "settings" => IconKind::Sliders,
        "search" => IconKind::Search,
        "refresh" => IconKind::Refresh,
        "warning" => IconKind::Warning,
        _ => IconKind::Bolt,
    }
}

fn capitalized(text: &str) -> String {
    let mut characters = text.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().chain(characters).collect(),
        None => String::new(),
    }
}

/// Câu trả lời chỉ được đặt chữ lớn ở dòng đầu; các dòng sau là lựa chọn thay thế.
fn hub_row(index: usize, item: &CommandItem) -> HubRow {
    let answer = hub::is_answer(item);
    HubRow {
        title: if answer {
            capitalized(&item.title).into()
        } else {
            item.title.as_str().into()
        },
        subtitle: item.subtitle.as_deref().unwrap_or_default().into(),
        icon: icon(item.icon_key),
        answer: answer && index == 0,
    }
}

pub fn hub_rows(state: &HubState) -> Vec<HubRow> {
    state
        .items()
        .iter()
        .enumerate()
        .map(|(index, item)| hub_row(index, item))
        .collect()
}

pub fn hub_subject(state: &HubState) -> HubRow {
    state
        .subject()
        .map(|item| hub_row(0, item))
        .unwrap_or_default()
}

pub fn action_rows(actions: &[ActionDescriptor]) -> Vec<HubRow> {
    actions
        .iter()
        .map(|action| HubRow {
            title: action.label.as_str().into(),
            subtitle: action.subtitle.as_deref().unwrap_or_default().into(),
            icon: icon(action.icon_key),
            answer: false,
        })
        .collect()
}

pub fn hub_hint(hint: Hint) -> HubHint {
    HubHint {
        key: hint.key.into(),
        label: hint.label.into(),
        command: match hint.command {
            Command::Up => HubCommand::Up,
            Command::Down => HubCommand::Down,
            Command::PageUp => HubCommand::PageUp,
            Command::PageDown => HubCommand::PageDown,
            Command::Accept => HubCommand::Accept,
            Command::OpenActions => HubCommand::OpenActions,
            Command::CloseActions => HubCommand::CloseActions,
            Command::Escape => HubCommand::Escape,
        },
    }
}

pub fn command(command: HubCommand) -> Command {
    match command {
        HubCommand::Up => Command::Up,
        HubCommand::Down => Command::Down,
        HubCommand::PageUp => Command::PageUp,
        HubCommand::PageDown => Command::PageDown,
        HubCommand::Accept => Command::Accept,
        HubCommand::OpenActions => Command::OpenActions,
        HubCommand::CloseActions => Command::CloseActions,
        HubCommand::Escape => Command::Escape,
    }
}

pub fn phase(phase: Phase) -> HubPhase {
    match phase {
        Phase::Idle => HubPhase::Idle,
        Phase::Searching => HubPhase::Searching,
        Phase::Results => HubPhase::Results,
        Phase::NoResults => HubPhase::NoResults,
        Phase::Actions => HubPhase::Actions,
        Phase::Confirm => HubPhase::Confirm,
    }
}

pub fn page(view: View) -> MainPage {
    match view {
        View::QuickHub => MainPage::QuickHub,
        View::DiskRadar => MainPage::DiskRadar,
        View::LanDrop => MainPage::LanDrop,
        View::Settings => MainPage::Settings,
    }
}

pub fn view(page: MainPage) -> View {
    match page {
        MainPage::QuickHub => View::QuickHub,
        MainPage::DiskRadar => View::DiskRadar,
        MainPage::LanDrop => View::LanDrop,
        MainPage::Settings => View::Settings,
    }
}

pub fn theme_mode(theme: ThemePreference) -> ThemeMode {
    match theme {
        ThemePreference::System => ThemeMode::System,
        ThemePreference::Light => ThemeMode::Light,
        ThemePreference::Dark => ThemeMode::Dark,
    }
}

pub fn theme_preference(mode: ThemeMode) -> ThemePreference {
    match mode {
        ThemeMode::System => ThemePreference::System,
        ThemeMode::Light => ThemePreference::Light,
        ThemeMode::Dark => ThemePreference::Dark,
    }
}

pub fn plugin_row(manifest: &PluginManifest) -> PluginRow {
    PluginRow {
        name: manifest.name.into(),
        version: manifest.version.into(),
        description: manifest.description.into(),
    }
}

pub fn address_row(address: Address) -> AddressRow {
    AddressRow {
        address: address.address.into(),
        kind: address.kind.into(),
        adapter: address.adapter.into(),
        usable: address.usable,
    }
}

pub fn job_row(line: JobLine) -> JobRow {
    JobRow {
        id: line.id.0.to_string().into(),
        label: line.label.into(),
        detail: line.detail.into(),
        state: match line.phase {
            JobPhase::Queued => JobState::Queued,
            JobPhase::Running => JobState::Running,
            JobPhase::Done => JobState::Done,
            JobPhase::Failed => JobState::Failed,
            JobPhase::Cancelled => JobState::Cancelled,
        },
        progress: line.progress,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_becomes_the_new_rows() {
        let model = VecModel::from(vec![1, 2, 3]);
        for rows in [vec![1, 9], vec![], vec![4, 5, 6, 7]] {
            sync_model(&model, rows.clone());
            assert_eq!(model.iter().collect::<Vec<_>>(), rows);
        }
    }

    #[test]
    fn vietnamese_first_letter_is_capitalized() {
        assert_eq!(capitalized("một đồng"), "Một đồng");
        assert_eq!(capitalized("đồng"), "Đồng");
        assert_eq!(capitalized(""), "");
    }
}
