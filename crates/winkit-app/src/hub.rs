//! Trạng thái của popup Quick Hub, không phụ thuộc cửa sổ.
//!
//! [`HubState`] nhận thao tác của người dùng và sự kiện truy vấn, trả về [`Effect`] để tầng ứng
//! dụng thực hiện.

use winkit_core::{
    ActionDescriptor, ActionPayload, ActionRisk, CommandItem, PluginRegistry, QueryEvent, QueryId,
};

/// Nguồn hành động cho một payload; chỉ tra bộ nhớ.
pub trait ActionCatalog {
    fn actions_for(&self, payload: &ActionPayload) -> Vec<ActionDescriptor>;
}

impl ActionCatalog for PluginRegistry {
    fn actions_for(&self, payload: &ActionPayload) -> Vec<ActionDescriptor> {
        PluginRegistry::actions_for(self, payload)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Up,
    Down,
    PageUp,
    PageDown,
    Accept,
    OpenActions,
    CloseActions,
    Escape,
}

/// Một lần chạy hành động đã được người dùng đồng ý.
#[derive(Debug, Clone)]
pub struct Execution {
    pub action_id: &'static str,
    pub payload: ActionPayload,
}

#[derive(Debug, Clone)]
pub enum Effect {
    None,
    Execute(Execution),
    Hide,
    /// Không làm được, kèm lý do để hiện cho người dùng.
    Explain(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    /// Đã gửi truy vấn, chưa có kết quả nào để hiện.
    Searching,
    Results,
    NoResults,
    Actions,
    Confirm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hint {
    pub key: &'static str,
    pub label: &'static str,
    pub command: Command,
}

struct ActionList {
    subject: CommandItem,
    actions: Vec<ActionDescriptor>,
    selected: usize,
}

struct Confirmation {
    title: String,
    execution: Execution,
    accept: bool,
    subject: CommandItem,
    /// Danh sách hành động để quay lại, nếu đi từ đó.
    back: Option<ActionList>,
}

enum Mode {
    List,
    Actions(ActionList),
    Confirm(Box<Confirmation>),
}

const PAGE: isize = 5;

pub struct HubState {
    query: String,
    active: Option<QueryId>,
    completed: bool,
    /// `false` khi `items` còn là kết quả của truy vấn trước, giữ lại để danh sách không nháy.
    fresh: bool,
    items: Vec<CommandItem>,
    /// Ví dụ tên ngắn bằng VNI chưa đủ dấu hiệu để tự nhận diện.
    text_actions: Vec<ActionDescriptor>,
    selected_key: Option<String>,
    /// Người dùng nhấn Enter trước khi kết quả của truy vấn mới về.
    accept_when_ready: bool,
    mode: Mode,
}

impl Default for HubState {
    fn default() -> Self {
        Self {
            query: String::new(),
            active: None,
            completed: false,
            fresh: true,
            items: Vec::new(),
            text_actions: Vec::new(),
            selected_key: None,
            accept_when_ready: false,
            mode: Mode::List,
        }
    }
}

impl HubState {
    /// Người dùng đổi nội dung ô nhập. `submit` chỉ được gọi khi có gì để tìm.
    pub fn set_query(&mut self, text: &str, submit: impl FnOnce(&str) -> QueryId) {
        self.query = text.to_owned();
        self.text_actions.clear();
        self.mode = Mode::List;
        self.accept_when_ready = false;
        self.completed = false;
        if text.trim().is_empty() {
            self.active = None;
            self.fresh = true;
            self.items.clear();
            self.selected_key = None;
        } else {
            self.active = Some(submit(text));
            self.fresh = false;
        }
    }

    /// Popup vừa ẩn: bỏ truy vấn đang chạy và đóng danh sách hành động.
    pub fn suspend(&mut self) {
        self.active = None;
        self.accept_when_ready = false;
        self.mode = Mode::List;
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub(crate) fn active_id(&self) -> Option<QueryId> {
        self.active
    }

    /// Nhận sự kiện truy vấn; sự kiện của truy vấn cũ bị bỏ qua.
    pub fn apply(&mut self, event: QueryEvent, catalog: &dyn ActionCatalog) -> Effect {
        match event {
            QueryEvent::Results { id, items } if Some(id) == self.active => {
                if !self.fresh {
                    // Truy vấn mới bắt đầu lại từ kết quả tốt nhất.
                    self.selected_key = None;
                }
                let previous = self.selected_index();
                self.items = items;
                self.fresh = true;
                let kept = self
                    .selected_key
                    .as_ref()
                    .is_some_and(|key| self.items.iter().any(|item| item.key == *key));
                if !kept {
                    let index = previous.min(self.items.len().saturating_sub(1));
                    let index = if self.selected_key.is_some() {
                        index
                    } else {
                        0
                    };
                    self.selected_key = self.items.get(index).map(|item| item.key.clone());
                }
            }
            QueryEvent::Completed(id) if Some(id) == self.active => {
                self.completed = true;
                if !self.fresh {
                    self.items.clear();
                    self.selected_key = None;
                    self.fresh = true;
                }
                if self.items.is_empty() {
                    self.text_actions =
                        catalog.actions_for(&ActionPayload::Text(self.query.as_str().into()));
                }
            }
            _ => return Effect::None,
        }
        if self.accept_when_ready && self.fresh && (!self.items.is_empty() || self.completed) {
            self.accept_when_ready = false;
            if !self.items.is_empty() {
                return self.run_selected(catalog);
            }
        }
        Effect::None
    }

    pub fn command(&mut self, command: Command, catalog: &dyn ActionCatalog) -> Effect {
        match command {
            Command::Up => self.step(-1, true),
            Command::Down => self.step(1, true),
            Command::PageUp => self.step(-PAGE, false),
            Command::PageDown => self.step(PAGE, false),
            Command::Accept => return self.accept(catalog),
            Command::OpenActions => match &self.mode {
                Mode::List => return self.open_actions(catalog),
                Mode::Actions(_) | Mode::Confirm(_) => self.step(1, true),
            },
            Command::CloseActions => {
                self.back();
            }
            Command::Escape => {
                if !self.back() {
                    return Effect::Hide;
                }
            }
        }
        Effect::None
    }

    /// Bấm chuột vào một kết quả.
    pub fn run_row(&mut self, index: usize, catalog: &dyn ActionCatalog) -> Effect {
        if !self.fresh || !self.select(index) {
            return Effect::None;
        }
        self.accept(catalog)
    }

    pub fn open_row_actions(&mut self, index: usize, catalog: &dyn ActionCatalog) -> Effect {
        if !self.select(index) {
            return Effect::None;
        }
        self.open_actions(catalog)
    }

    /// Bấm chuột vào một hành động.
    pub fn run_action(&mut self, index: usize) -> Effect {
        match &mut self.mode {
            Mode::Actions(list) if index < list.actions.len() => {
                list.selected = index;
                self.run_selected_action()
            }
            _ => Effect::None,
        }
    }

    /// Trả lời câu hỏi xác nhận.
    pub fn confirm(&mut self, accept: bool) -> Effect {
        match std::mem::replace(&mut self.mode, Mode::List) {
            Mode::Confirm(confirmation) => {
                if accept {
                    return Effect::Execute(confirmation.execution);
                }
                if let Some(list) = confirmation.back {
                    self.mode = Mode::Actions(list);
                }
            }
            other => self.mode = other,
        }
        Effect::None
    }

    fn accept(&mut self, catalog: &dyn ActionCatalog) -> Effect {
        match &self.mode {
            Mode::Confirm(confirmation) => {
                let accept = confirmation.accept;
                self.confirm(accept)
            }
            Mode::Actions(_) => self.run_selected_action(),
            Mode::List if self.active.is_some() && !self.fresh => {
                // Không chạy nhầm kết quả của nội dung cũ.
                self.accept_when_ready = true;
                Effect::None
            }
            Mode::List => self.run_selected(catalog),
        }
    }

    fn run_selected(&mut self, catalog: &dyn ActionCatalog) -> Effect {
        let Some(item) = self.items.get(self.selected_index()).cloned() else {
            return Effect::None;
        };
        let Some(action_id) = item.default_action_id else {
            return self.open_actions(catalog);
        };
        let payload = payload_of(&item);
        let descriptor = catalog
            .actions_for(&payload)
            .into_iter()
            .find(|action| action.id == action_id);
        let execution = Execution { action_id, payload };
        match descriptor {
            Some(action) if action.risk == ActionRisk::Destructive => {
                self.ask(action.label, execution, item, None);
                Effect::None
            }
            Some(_) => Effect::Execute(execution),
            None => Effect::Explain("Hành động này không còn khả dụng"),
        }
    }

    fn run_selected_action(&mut self) -> Effect {
        let Mode::Actions(list) = std::mem::replace(&mut self.mode, Mode::List) else {
            return Effect::None;
        };
        let Some(action) = list.actions.get(list.selected).cloned() else {
            return Effect::None;
        };
        let execution = Execution {
            action_id: action.id,
            payload: payload_of(&list.subject),
        };
        if action.risk == ActionRisk::Destructive {
            self.ask(action.label, execution, list.subject.clone(), Some(list));
            return Effect::None;
        }
        Effect::Execute(execution)
    }

    fn ask(
        &mut self,
        title: String,
        execution: Execution,
        subject: CommandItem,
        back: Option<ActionList>,
    ) {
        self.mode = Mode::Confirm(Box::new(Confirmation {
            title,
            execution,
            // Mặc định là "Hủy", để nhấn Enter hai lần liên tiếp không xóa nhầm.
            accept: false,
            subject,
            back,
        }));
    }

    fn open_actions(&mut self, catalog: &dyn ActionCatalog) -> Effect {
        if !self.fresh {
            return Effect::None;
        }
        let (subject, actions) = if let Some(item) = self.items.get(self.selected_index()) {
            (item.clone(), catalog.actions_for(&payload_of(item)))
        } else if self.completed && !self.text_actions.is_empty() {
            let text = CommandItem {
                key: "hub.input".into(),
                provider_id: "hub",
                title: self.query.clone(),
                subtitle: None,
                icon_key: "text-convert",
                score: 0,
                payload: Some(ActionPayload::Text(self.query.as_str().into())),
                default_action_id: None,
            };
            (text, self.text_actions.clone())
        } else {
            return Effect::None;
        };
        if actions.is_empty() {
            return Effect::Explain("Mục này chưa có hành động nào");
        }
        let selected = actions
            .iter()
            .position(|action| Some(action.id) == subject.default_action_id)
            .unwrap_or(0);
        self.mode = Mode::Actions(ActionList {
            subject,
            actions,
            selected,
        });
        Effect::None
    }

    /// Lùi một bước. `false` nếu đang ở danh sách kết quả.
    fn back(&mut self) -> bool {
        match std::mem::replace(&mut self.mode, Mode::List) {
            Mode::List => false,
            Mode::Actions(_) => true,
            Mode::Confirm(confirmation) => {
                if let Some(list) = confirmation.back {
                    self.mode = Mode::Actions(list);
                }
                true
            }
        }
    }

    fn step(&mut self, delta: isize, wrap: bool) {
        match &mut self.mode {
            Mode::Confirm(confirmation) => confirmation.accept = !confirmation.accept,
            Mode::Actions(list) => {
                list.selected = stepped(list.selected, delta, list.actions.len(), wrap);
            }
            Mode::List => {
                let index = stepped(self.selected_index(), delta, self.items.len(), wrap);
                self.select(index);
            }
        }
    }

    fn select(&mut self, index: usize) -> bool {
        let key = self.items.get(index).map(|item| item.key.clone());
        let found = key.is_some();
        if found {
            self.selected_key = key;
        }
        found
    }

    pub fn selected_index(&self) -> usize {
        self.selected_key
            .as_ref()
            .and_then(|key| self.items.iter().position(|item| item.key == *key))
            .unwrap_or(0)
    }

    pub fn items(&self) -> &[CommandItem] {
        &self.items
    }

    /// Mục đang nói tới khi xem hành động hoặc xác nhận.
    pub fn subject(&self) -> Option<&CommandItem> {
        match &self.mode {
            Mode::List => None,
            Mode::Actions(list) => Some(&list.subject),
            Mode::Confirm(confirmation) => Some(&confirmation.subject),
        }
    }

    pub fn actions(&self) -> (&[ActionDescriptor], usize) {
        match &self.mode {
            Mode::Actions(list) => (&list.actions, list.selected),
            _ => (&[], 0),
        }
    }

    /// Nhãn hành động đang chờ xác nhận và nút đang được chọn (`true` là "Thực hiện").
    pub fn confirmation(&self) -> Option<(&str, bool)> {
        match &self.mode {
            Mode::Confirm(confirmation) => Some((&confirmation.title, confirmation.accept)),
            _ => None,
        }
    }

    pub fn phase(&self) -> Phase {
        match &self.mode {
            Mode::Actions(_) => Phase::Actions,
            Mode::Confirm(_) => Phase::Confirm,
            Mode::List if !self.items.is_empty() => Phase::Results,
            Mode::List if self.query.trim().is_empty() => Phase::Idle,
            Mode::List if self.completed => Phase::NoResults,
            Mode::List => Phase::Searching,
        }
    }

    /// Chỉ những phím có tác dụng ngay lúc này.
    pub fn hints(&self) -> Vec<Hint> {
        let hint = |key, label, command| Hint {
            key,
            label,
            command,
        };
        match self.phase() {
            Phase::NoResults if !self.text_actions.is_empty() => vec![
                hint("Tab", "Hành động", Command::OpenActions),
                hint("Esc", "Đóng", Command::Escape),
            ],
            Phase::Idle | Phase::Searching | Phase::NoResults => {
                vec![hint("Esc", "Đóng", Command::Escape)]
            }
            Phase::Results => {
                let mut hints = Vec::new();
                if self.items.len() > 1 {
                    hints.push(hint("↓", "Chọn", Command::Down));
                }
                let item = self.items.get(self.selected_index());
                if let Some(item) = item.filter(|item| item.default_action_id.is_some()) {
                    let label = if is_answer(item) {
                        "Sao chép"
                    } else {
                        "Chạy"
                    };
                    hints.push(hint("Enter", label, Command::Accept));
                }
                hints.push(hint("Tab", "Hành động", Command::OpenActions));
                hints.push(hint("Esc", "Đóng", Command::Escape));
                hints
            }
            Phase::Actions => {
                let mut hints = Vec::new();
                if self.actions().0.len() > 1 {
                    hints.push(hint("↓", "Chọn", Command::Down));
                }
                hints.push(hint("Enter", "Chạy", Command::Accept));
                hints.push(hint("Esc", "Quay lại", Command::Escape));
                hints
            }
            Phase::Confirm => vec![
                hint("← →", "Đổi lựa chọn", Command::Down),
                hint("Enter", "Đồng ý với nút đang chọn", Command::Accept),
                hint("Esc", "Quay lại", Command::Escape),
            ],
        }
    }
}

fn payload_of(item: &CommandItem) -> ActionPayload {
    item.payload.clone().unwrap_or(ActionPayload::Empty)
}

fn stepped(index: usize, delta: isize, len: usize, wrap: bool) -> usize {
    let Some(last) = len.checked_sub(1) else {
        return 0;
    };
    match index.checked_add_signed(delta) {
        Some(next) if next <= last => next,
        Some(_) => {
            if wrap {
                0
            } else {
                last
            }
        }
        None => {
            if wrap {
                last
            } else {
                0
            }
        }
    }
}

/// Mục mà tiêu đề đã là câu trả lời cho nội dung vừa gõ, như số tiền đọc thành chữ.
pub fn is_answer(item: &CommandItem) -> bool {
    item.default_action_id.is_some()
        && matches!(&item.payload, Some(ActionPayload::Text(text)) if text.trim() != item.title)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Catalog(Vec<ActionDescriptor>);

    impl ActionCatalog for Catalog {
        fn actions_for(&self, _payload: &ActionPayload) -> Vec<ActionDescriptor> {
            self.0.clone()
        }
    }

    fn action(id: &'static str, risk: ActionRisk) -> ActionDescriptor {
        ActionDescriptor {
            id,
            label: format!("Nhãn {id}"),
            subtitle: None,
            icon_key: "copy",
            risk,
        }
    }

    fn catalog() -> Catalog {
        Catalog(vec![
            action("t.copy", ActionRisk::Safe),
            action("t.delete", ActionRisk::Destructive),
        ])
    }

    fn item(key: &str) -> CommandItem {
        CommandItem {
            key: key.into(),
            provider_id: "t.p",
            title: format!("Kết quả {key}"),
            subtitle: None,
            icon_key: "money",
            score: 1,
            payload: Some(ActionPayload::Text("gốc".into())),
            default_action_id: Some("t.copy"),
        }
    }

    fn results(id: u64, keys: &[&str]) -> QueryEvent {
        QueryEvent::Results {
            id: QueryId(id),
            items: keys.iter().map(|key| item(key)).collect(),
        }
    }

    /// Trạng thái sau khi gõ và nhận `keys` cho truy vấn số 1.
    fn with_results(keys: &[&str]) -> HubState {
        let mut hub = HubState::default();
        hub.set_query("a", |_| QueryId(1));
        hub.apply(results(1, keys), &catalog());
        hub
    }

    fn selected(hub: &HubState) -> &str {
        &hub.items()[hub.selected_index()].key
    }

    fn executed(effect: &Effect) -> Option<&'static str> {
        match effect {
            Effect::Execute(execution) => Some(execution.action_id),
            _ => None,
        }
    }

    #[test]
    fn no_results_only_after_completion() {
        let mut hub = HubState::default();
        assert_eq!(hub.phase(), Phase::Idle);
        hub.set_query("abc", |_| QueryId(1));
        assert_eq!(hub.phase(), Phase::Searching);
        hub.apply(results(1, &[]), &catalog());
        assert_eq!(hub.phase(), Phase::Searching);
        hub.apply(QueryEvent::Completed(QueryId(1)), &catalog());
        assert_eq!(hub.phase(), Phase::NoResults);
    }

    #[test]
    fn blank_text_is_idle_and_submits_nothing() {
        let mut hub = with_results(&["a"]);
        hub.set_query("  ", |_| panic!("không được gửi truy vấn rỗng"));
        assert_eq!(hub.phase(), Phase::Idle);
        // Truy vấn cũ kết thúc muộn không được hiện "Không có kết quả".
        hub.apply(QueryEvent::Completed(QueryId(1)), &catalog());
        assert_eq!(hub.phase(), Phase::Idle);
    }

    #[test]
    fn events_of_old_queries_are_ignored() {
        let mut hub = HubState::default();
        hub.set_query("a", |_| QueryId(1));
        hub.set_query("ab", |_| QueryId(2));
        hub.apply(results(1, &["cũ"]), &catalog());
        hub.apply(QueryEvent::Completed(QueryId(1)), &catalog());
        assert_eq!(hub.phase(), Phase::Searching);
        hub.apply(results(2, &["mới"]), &catalog());
        assert_eq!(selected(&hub), "mới");
    }

    #[test]
    fn selection_follows_the_key_while_results_stream_in() {
        let mut hub = with_results(&["a", "b", "c"]);
        hub.command(Command::Down, &catalog());
        assert_eq!(selected(&hub), "b");
        hub.apply(results(1, &["x", "a", "b"]), &catalog());
        assert_eq!(selected(&hub), "b");
        // Mục đang chọn biến mất: giữ vị trí gần nhất thay vì nhảy về đầu.
        hub.apply(results(1, &["x", "a"]), &catalog());
        assert_eq!(selected(&hub), "a");
    }

    #[test]
    fn new_query_starts_from_the_best_result() {
        let mut hub = with_results(&["a", "b"]);
        hub.command(Command::Down, &catalog());
        hub.set_query("ab", |_| QueryId(2));
        // Kết quả cũ còn hiện cho đến khi có kết quả mới.
        assert_eq!(hub.phase(), Phase::Results);
        hub.apply(results(2, &["a", "b"]), &catalog());
        assert_eq!(selected(&hub), "a");
    }

    #[test]
    fn enter_never_runs_a_stale_result() {
        let mut hub = with_results(&["cũ"]);
        hub.set_query("ab", |_| QueryId(2));
        assert_eq!(executed(&hub.command(Command::Accept, &catalog())), None);
        let effect = hub.apply(results(2, &["mới"]), &catalog());
        assert_eq!(executed(&effect), Some("t.copy"));
        // Chỉ chạy một lần.
        let again = hub.apply(results(2, &["mới", "khác"]), &catalog());
        assert_eq!(executed(&again), None);
    }

    #[test]
    fn stale_results_disappear_when_the_new_query_finds_nothing() {
        let mut hub = with_results(&["cũ"]);
        hub.set_query("ab", |_| QueryId(2));
        hub.apply(QueryEvent::Completed(QueryId(2)), &catalog());
        assert_eq!(hub.phase(), Phase::NoResults);
    }

    #[test]
    fn escape_closes_the_action_list_before_the_popup() {
        let mut hub = with_results(&["a"]);
        hub.command(Command::OpenActions, &catalog());
        assert_eq!(hub.phase(), Phase::Actions);
        assert!(matches!(
            hub.command(Command::Escape, &catalog()),
            Effect::None
        ));
        assert_eq!(hub.phase(), Phase::Results);
        assert!(matches!(
            hub.command(Command::Escape, &catalog()),
            Effect::Hide
        ));
    }

    #[test]
    fn action_list_starts_at_the_default_action_and_runs_the_chosen_one() {
        let safe = Catalog(vec![
            action("t.other", ActionRisk::Safe),
            action("t.copy", ActionRisk::Safe),
        ]);
        let mut hub = with_results(&["a"]);
        hub.command(Command::OpenActions, &safe);
        assert_eq!(hub.actions().1, 1);
        hub.command(Command::Down, &safe);
        assert_eq!(hub.actions().1, 0, "đi quá cuối thì vòng về đầu");
        let effect = hub.command(Command::Accept, &safe);
        assert_eq!(executed(&effect), Some("t.other"));
        assert_eq!(hub.phase(), Phase::Results);
    }

    #[test]
    fn destructive_action_needs_a_deliberate_yes() {
        let mut hub = with_results(&["a"]);
        hub.command(Command::OpenActions, &catalog());
        assert_eq!(executed(&hub.run_action(1)), None);
        assert_eq!(hub.confirmation(), Some(("Nhãn t.delete", false)));
        // Enter ngay lập tức rơi vào "Hủy" và quay lại danh sách hành động.
        assert_eq!(executed(&hub.command(Command::Accept, &catalog())), None);
        assert_eq!(hub.phase(), Phase::Actions);
        hub.run_action(1);
        hub.command(Command::Down, &catalog());
        let effect = hub.command(Command::Accept, &catalog());
        assert_eq!(executed(&effect), Some("t.delete"));
    }

    #[test]
    fn missing_descriptor_never_runs_the_default_action() {
        let mut hub = with_results(&["a"]);
        assert!(matches!(
            hub.run_row(0, &Catalog(vec![])),
            Effect::Explain(_)
        ));
    }

    #[test]
    fn clicking_an_old_row_does_not_run_the_next_result() {
        let mut hub = with_results(&["a"]);
        hub.set_query("b", |_| QueryId(2));
        assert!(matches!(hub.run_row(0, &catalog()), Effect::None));
        assert!(matches!(
            hub.apply(results(2, &["b"]), &catalog()),
            Effect::None
        ));
    }

    #[test]
    fn destructive_default_action_is_confirmed_too() {
        let mut hub = HubState::default();
        hub.set_query("a", |_| QueryId(1));
        let mut dangerous = item("a");
        dangerous.default_action_id = Some("t.delete");
        hub.apply(
            QueryEvent::Results {
                id: QueryId(1),
                items: vec![dangerous],
            },
            &catalog(),
        );
        assert_eq!(executed(&hub.run_row(0, &catalog())), None);
        assert_eq!(hub.phase(), Phase::Confirm);
        assert_eq!(executed(&hub.confirm(true)), Some("t.delete"));
    }

    #[test]
    fn command_without_payload_runs_with_empty() {
        let mut hub = HubState::default();
        hub.set_query("a", |_| QueryId(1));
        let mut plain = item("a");
        plain.payload = None;
        hub.apply(
            QueryEvent::Results {
                id: QueryId(1),
                items: vec![plain],
            },
            &catalog(),
        );
        let Effect::Execute(execution) = hub.command(Command::Accept, &catalog()) else {
            panic!("phải chạy ngay");
        };
        assert!(matches!(execution.payload, ActionPayload::Empty));
    }

    #[test]
    fn typing_leaves_the_action_list() {
        let mut hub = with_results(&["a"]);
        hub.command(Command::OpenActions, &catalog());
        hub.set_query("ab", |_| QueryId(2));
        assert_eq!(hub.phase(), Phase::Results);
    }

    #[test]
    fn hints_list_only_what_works_now() {
        let keys = |hub: &HubState| hub.hints().iter().map(|h| h.key).collect::<Vec<_>>();
        assert_eq!(keys(&HubState::default()), ["Esc"]);
        assert_eq!(keys(&with_results(&["a"])), ["Enter", "Tab", "Esc"]);
        assert_eq!(
            keys(&with_results(&["a", "b"])),
            ["↓", "Enter", "Tab", "Esc"]
        );
    }

    #[test]
    fn page_keys_stop_at_the_ends() {
        let mut hub = with_results(&["a", "b", "c"]);
        hub.command(Command::PageDown, &catalog());
        assert_eq!(selected(&hub), "c");
        hub.command(Command::PageUp, &catalog());
        assert_eq!(selected(&hub), "a");
        hub.command(Command::Up, &catalog());
        assert_eq!(selected(&hub), "c");
    }

    #[test]
    fn hidden_popup_ignores_late_events() {
        let mut hub = HubState::default();
        hub.set_query("a", |_| QueryId(1));
        hub.suspend();
        hub.apply(QueryEvent::Completed(QueryId(1)), &catalog());
        assert_eq!(hub.phase(), Phase::Searching);
        hub.apply(results(1, &["a"]), &catalog());
        assert!(hub.items().is_empty());
    }
}
