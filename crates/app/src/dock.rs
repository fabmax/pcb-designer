//! Tool windows, IntelliJ style: a narrow bar of icon buttons on the left and right
//! window edges, one button per panel. Each bar has a top and a bottom group; the left
//! bar also holds the bottom area's group at its foot. A group shows at most one panel;
//! clicking its button again hides it. When both groups of a side show a panel, they
//! stack (top over bottom) with a draggable split. Buttons are dragged to reorder them or
//! to move a panel to another group. Panels never open or switch on their own.
//!
//! A panel can be hidden (View → Panels): it has no button then, until it is shown
//! again (its key, the menu, Reset panel layout). A new window shows few panels
//! ([`Dock::reduced`]).
//!
//! [`Dock`] is the saved state (the groups, which panel each shows, the sizes). [`Unseen`]
//! counts problems that appeared while the Messages panel was hidden (its badge).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::{Deserialize, Serialize};

use crate::icons::Icon;
use crate::keymap::Action;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Panel {
    Project,
    /// Git: the changes, commit and push (not in the browser).
    Git,
    Messages,
    Properties,
    /// Gone: tool settings show in Properties. Kept so saved layouts naming it still
    /// load (an unknown name would reset all settings); never available.
    ToolSettings,
    BoardSetup,
    SchematicSetup,
    Overview,
    Nets,
    Parts,
    Activity,
    Simulation,
    /// Chats with AI agents (not in the browser).
    Chat,
    /// The browser's storage (`files_panel.rs`); the browser build only.
    Files,
}

/// A group of panel buttons and the place its panel shows in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    LeftTop,
    LeftBottom,
    RightTop,
    RightBottom,
    Bottom,
}

/// A window edge with panels: left and right (each two stacked groups), bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Bottom,
}

impl Group {
    pub const ALL: [Group; 5] = [Group::LeftTop, Group::LeftBottom, Group::RightTop, Group::RightBottom, Group::Bottom];

    /// The groups on a side, top first.
    pub fn on(side: Side) -> &'static [Group] {
        match side {
            Side::Left => &[Group::LeftTop, Group::LeftBottom],
            Side::Right => &[Group::RightTop, Group::RightBottom],
            Side::Bottom => &[Group::Bottom],
        }
    }
}

impl Panel {
    pub const ALL: [Panel; 14] = [
        Panel::Project,
        Panel::Chat,
        Panel::Git,
        Panel::Messages,
        Panel::Properties,
        Panel::ToolSettings,
        Panel::BoardSetup,
        Panel::SchematicSetup,
        Panel::Overview,
        Panel::Nets,
        Panel::Parts,
        Panel::Activity,
        Panel::Simulation,
        Panel::Files,
    ];

    /// Whether this build has the panel: the Files panel is the browser's, whose files
    /// live in its storage.
    pub fn available(self) -> bool {
        match self {
            Panel::Files => cfg!(target_arch = "wasm32"),
            Panel::Git | Panel::Chat => cfg!(not(target_arch = "wasm32")),
            Panel::ToolSettings => false,
            Panel::Project
            | Panel::Messages
            | Panel::Properties
            | Panel::BoardSetup
            | Panel::SchematicSetup
            | Panel::Overview
            | Panel::Nets
            | Panel::Parts
            | Panel::Activity
            | Panel::Simulation => true,
        }
    }

    /// Where the panel is by default (and after Reset layout).
    pub fn default_group(self) -> Group {
        match self {
            Panel::Project | Panel::Git | Panel::Chat => Group::LeftTop,
            Panel::Files => Group::LeftBottom,
            Panel::Messages | Panel::Activity => Group::Bottom,
            Panel::Properties | Panel::ToolSettings | Panel::BoardSetup | Panel::SchematicSetup | Panel::Overview => {
                Group::RightTop
            }
            Panel::Nets | Panel::Parts | Panel::Simulation => Group::RightBottom,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Panel::Project => "Project",
            Panel::Git => "Git",
            Panel::Chat => "Chat",
            Panel::Messages => "Messages",
            Panel::Properties => "Properties",
            Panel::ToolSettings => "Tool settings",
            Panel::BoardSetup => "Board setup",
            Panel::SchematicSetup => "Schematic setup",
            Panel::Overview => "Overview",
            Panel::Nets => "Nets",
            Panel::Parts => "Parts",
            Panel::Activity => "Agent activity",
            Panel::Simulation => "Simulation",
            Panel::Files => "Files",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Panel::Project => Icon::Tree,
            Panel::Git => Icon::Commit,
            Panel::Chat => Icon::Chat,
            Panel::Messages => Icon::Messages,
            Panel::Properties => Icon::Properties,
            Panel::ToolSettings => Icon::Wrench,
            Panel::BoardSetup => Icon::BoardSetup,
            Panel::SchematicSetup => Icon::SchematicSetup,
            Panel::Overview => Icon::Info,
            Panel::Nets => Icon::Nets,
            Panel::Parts => Icon::Part,
            Panel::Activity => Icon::Agent,
            Panel::Simulation => Icon::Simulation,
            Panel::Files => Icon::Files,
        }
    }

    /// The keyboard action showing or hiding it.
    pub fn action(self) -> Action {
        match self {
            Panel::Project => Action::PanelProject,
            Panel::Git => Action::PanelGit,
            Panel::Chat => Action::PanelChat,
            Panel::Messages => Action::PanelMessages,
            Panel::Properties => Action::PanelProperties,
            Panel::ToolSettings => Action::PanelToolSettings,
            Panel::BoardSetup => Action::PanelBoardSetup,
            Panel::SchematicSetup => Action::PanelSchematicSetup,
            Panel::Overview => Action::PanelOverview,
            Panel::Nets => Action::PanelNets,
            Panel::Parts => Action::PanelParts,
            Panel::Activity => Action::PanelActivity,
            Panel::Simulation => Action::PanelSimulation,
            Panel::Files => Action::PanelFiles,
        }
    }

    pub fn of_action(action: Action) -> Option<Panel> {
        Panel::ALL.into_iter().find(|p| p.action() == action)
    }

    /// By its saved name (`board_setup`), for `--panel`.
    pub fn parse(name: &str) -> Option<Panel> {
        serde_json::from_value(serde_json::Value::String(name.replace('-', "_"))).ok()
    }
}

/// The panel groups, which panel each shows, and the sizes (points). Saved in the
/// settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Dock {
    /// The panels of each group in bar order. Panels missing from every group (added in
    /// a later version) go to their default group.
    pub groups: BTreeMap<Group, Vec<Panel>>,
    /// The panel each group shows.
    pub open: BTreeMap<Group, Panel>,
    pub left_width: f32,
    pub right_width: f32,
    pub bottom_height: f32,
    /// The upper panel's share of a side's height when two panels stack.
    pub left_split: f32,
    pub right_split: f32,
    /// Panels without a button in their bar (View → Panels); never open.
    pub hidden: BTreeSet<Panel>,
}

impl Default for Dock {
    fn default() -> Self {
        let mut groups: BTreeMap<Group, Vec<Panel>> = Group::ALL.iter().map(|&g| (g, Vec::new())).collect();
        for p in Panel::ALL.into_iter().filter(|p| p.available()) {
            groups.entry(p.default_group()).or_default().push(p);
        }
        let mut open = BTreeMap::from([
            (Group::LeftTop, Panel::Project),
            (Group::RightTop, Panel::Properties),
            (Group::RightBottom, Panel::Parts),
        ]);
        // The browser's files are easy to miss otherwise.
        if Panel::Files.available() {
            open.insert(Group::LeftBottom, Panel::Files);
        }
        Dock {
            groups,
            open,
            left_width: 300.0,
            right_width: 300.0,
            bottom_height: 200.0,
            left_split: 0.5,
            right_split: 0.5,
            hidden: BTreeSet::new(),
        }
    }
}

impl Dock {
    /// Every panel this build has in exactly one group (after loading a file from another
    /// version or build, or a hand edit); open panels in their group. A panel the layout
    /// doesn't know yet is opened if it is by default.
    pub fn normalize(&mut self) {
        let mut seen = HashSet::new();
        for g in Group::ALL {
            let list = self.groups.entry(g).or_default();
            list.retain(|p| p.available() && seen.insert(*p));
        }
        let defaults = Dock::default();
        for p in Panel::ALL.into_iter().filter(|p| p.available()) {
            if !seen.contains(&p) {
                let group = p.default_group();
                self.groups.entry(group).or_default().push(p);
                // A panel new to this layout shows if it does by default (and its
                // group shows nothing else).
                if defaults.open(group) == Some(p) {
                    self.open.entry(group).or_insert(p);
                }
            }
        }
        let (groups, hidden) = (&self.groups, &self.hidden);
        self.open.retain(|g, p| groups.get(g).is_some_and(|l| l.contains(p)) && !hidden.contains(p));
        for split in [&mut self.left_split, &mut self.right_split] {
            if !split.is_finite() {
                *split = 0.5;
            }
            *split = split.clamp(0.15, 0.85);
        }
    }

    /// The panels of `group`, in bar order, hidden ones too.
    pub fn panels(&self, group: Group) -> &[Panel] {
        self.groups.get(&group).map_or(&[], |v| v.as_slice())
    }

    /// The buttons of `group`'s bar: its panels that aren't hidden.
    pub fn bar(&self, group: Group) -> Vec<Panel> {
        self.panels(group).iter().copied().filter(|p| !self.is_hidden(*p)).collect()
    }

    pub fn is_hidden(&self, panel: Panel) -> bool {
        self.hidden.contains(&panel)
    }

    /// Take `panel`'s button out of its bar (closing it), or put it back.
    pub fn set_hidden(&mut self, panel: Panel, hidden: bool) {
        if hidden {
            if self.is_open(panel) {
                self.hide(self.group_of(panel));
            }
            self.hidden.insert(panel);
        } else {
            self.hidden.remove(&panel);
        }
    }

    /// The panels of a new window: `from`'s arrangement and sizes, with only Properties
    /// and `with` (the Parts panel for a schematic or board) in the bars, open.
    pub fn reduced(from: &Dock, with: Option<Panel>) -> Dock {
        let mut d = from.clone();
        d.open.clear();
        d.hidden = Panel::ALL.into_iter().filter(|p| p.available()).collect();
        for p in std::iter::once(Panel::Properties).chain(with) {
            d.show(p);
        }
        d
    }

    /// The group `panel` is in.
    pub fn group_of(&self, panel: Panel) -> Group {
        Group::ALL.into_iter().find(|g| self.panels(*g).contains(&panel)).unwrap_or(panel.default_group())
    }

    /// The panel `group` shows.
    pub fn open(&self, group: Group) -> Option<Panel> {
        self.open.get(&group).copied()
    }

    pub fn is_open(&self, panel: Panel) -> bool {
        self.open(self.group_of(panel)) == Some(panel)
    }

    /// Show `panel` (replacing its group's panel), or hide it if it is showing.
    pub fn toggle(&mut self, panel: Panel) {
        if self.is_open(panel) { self.hide(self.group_of(panel)) } else { self.show(panel) }
    }

    /// Open `panel` in its group (its button back in the bar if it was hidden).
    pub fn show(&mut self, panel: Panel) {
        if !panel.available() {
            return;
        }
        self.hidden.remove(&panel);
        self.open.insert(self.group_of(panel), panel);
    }

    pub fn hide(&mut self, group: Group) {
        self.open.remove(&group);
    }

    /// Put `panel` into `group` before the button at `index` of its bar (as it is now;
    /// past the last: at the end). An open panel stays open in its new group.
    pub fn move_panel(&mut self, panel: Panel, group: Group, index: usize) {
        let before = self.bar(group).get(index).copied();
        if before == Some(panel) {
            return;
        }
        let from = self.group_of(panel);
        let was_open = self.is_open(panel);
        let list = self.groups.entry(from).or_default();
        let Some(at) = list.iter().position(|p| *p == panel) else { return };
        list.remove(at);
        let list = self.groups.entry(group).or_default();
        let index = before.and_then(|b| list.iter().position(|p| *p == b)).unwrap_or(list.len());
        list.insert(index, panel);
        if was_open {
            self.open.remove(&from);
            self.open.insert(group, panel);
        }
    }

    /// The panels a side shows, top first.
    pub fn shown(&self, side: Side) -> Vec<(Group, Panel)> {
        Group::on(side).iter().filter_map(|&g| Some((g, self.open(g)?))).collect()
    }

    /// Size of a side's panels (width, or height for the bottom).
    pub fn size(&self, side: Side) -> f32 {
        match side {
            Side::Left => self.left_width,
            Side::Right => self.right_width,
            Side::Bottom => self.bottom_height,
        }
    }

    pub fn set_size(&mut self, side: Side, size: f32) {
        let size = size.round();
        match side {
            Side::Left => self.left_width = size,
            Side::Right => self.right_width = size,
            Side::Bottom => self.bottom_height = size,
        }
    }

    /// The upper panel's share when two stack on `side`.
    pub fn split(&self, side: Side) -> f32 {
        match side {
            Side::Left => self.left_split,
            _ => self.right_split,
        }
    }

    pub fn set_split(&mut self, side: Side, split: f32) {
        let split = (split.clamp(0.15, 0.85) * 1000.0).round() / 1000.0;
        match side {
            Side::Left => self.left_split = split,
            _ => self.right_split = split,
        }
    }
}

/// Where a group was drawn in its bar this frame: its area and its buttons, top first.
#[derive(Clone, Debug)]
pub struct DropZone {
    pub group: Group,
    pub rect: egui::Rect,
    pub buttons: Vec<egui::Rect>,
}

/// Where a dragged button dropped at `pos` goes: the nearest group of the bar under the
/// pointer (with some slack sideways), before the first button below the pointer.
pub fn drop_target(zones: &[DropZone], pos: egui::Pos2) -> Option<(Group, usize)> {
    const SLACK: f32 = 14.0;
    let zone = zones
        .iter()
        .filter(|z| z.rect.x_range().expand(SLACK).contains(pos.x))
        .min_by(|a, b| a.rect.distance_to_pos(pos).total_cmp(&b.rect.distance_to_pos(pos)))?;
    Some((zone.group, zone.buttons.iter().filter(|b| b.center().y < pos.y).count()))
}

/// Problems that appeared since the Messages panel was last seen. Problems are
/// identified by a key (a hash of their section and text).
#[derive(Debug, Default)]
pub struct Unseen {
    seen: HashSet<u64>,
    /// Current problems not seen yet.
    pub new: usize,
    /// All current problems.
    pub total: usize,
    /// Whether some of them are errors (not only warnings).
    pub errors: bool,
}

impl Unseen {
    /// Update with the current problems; while `visible` they all count as seen. A
    /// problem that goes away and comes back is new again.
    pub fn update(&mut self, keys: impl IntoIterator<Item = u64>, visible: bool) {
        let current: HashSet<u64> = keys.into_iter().collect();
        if visible {
            self.seen = current.clone();
        } else {
            self.seen.retain(|k| current.contains(k));
        }
        self.new = current.difference(&self.seen).count();
        self.total = current.len();
    }
}

/// Key of a problem for [`Unseen`].
pub fn problem_key(section: &str, text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (section, text).hash(&mut h);
    h.finish()
}

/// Contents of a panel, clipped to its current size. egui grows a resizable panel to fit
/// content that overflows it and keeps that size, so a single frame of overflow (a grid
/// laid out with the previous selection's column widths) would widen the panel for good.
pub fn fixed_size<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let rect = ui.available_rect_before_wrap();
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(*ui.layout()));
    ui.advance_cursor_after_rect(rect);
    add(&mut child)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_panel_per_group() {
        let mut d = Dock::default();
        assert_eq!((d.open(Group::LeftTop), d.open(Group::RightTop)), (Some(Panel::Project), Some(Panel::Properties)));
        d.toggle(Panel::Overview);
        assert_eq!(d.open(Group::RightTop), Some(Panel::Overview), "switches the group's panel");
        assert_eq!(d.open(Group::LeftTop), Some(Panel::Project), "other groups stay");
        d.toggle(Panel::Overview);
        assert_eq!(d.open(Group::RightTop), None, "clicking the open panel hides it");
        d.toggle(Panel::Messages);
        assert!(d.is_open(Panel::Messages));
        assert_eq!(Panel::parse("board-setup"), Some(Panel::BoardSetup));
        assert_eq!(Panel::parse("board_setup"), Some(Panel::BoardSetup));
        assert_eq!(Panel::parse("nope"), None);
        for p in Panel::ALL {
            assert_eq!(Panel::of_action(p.action()), Some(p));
        }
    }

    #[test]
    fn panels_stack_and_move() {
        let mut d = Dock::default();
        assert_eq!(d.shown(Side::Right), [(Group::RightTop, Panel::Properties), (Group::RightBottom, Panel::Parts)]);
        d.show(Panel::Nets);
        assert_eq!(d.shown(Side::Right), [(Group::RightTop, Panel::Properties), (Group::RightBottom, Panel::Nets)]);
        // Reorder within a group: Overview before Properties.
        d.move_panel(Panel::Overview, Group::RightTop, 0);
        assert_eq!(d.panels(Group::RightTop)[0], Panel::Overview);
        // Moving down within the group counts positions as they are now.
        d.move_panel(Panel::Overview, Group::RightTop, 2);
        assert_eq!(&d.panels(Group::RightTop)[..3], [Panel::Properties, Panel::Overview, Panel::BoardSetup]);
        // To another side: an open panel stays open there, replacing that group's one.
        d.move_panel(Panel::Properties, Group::LeftBottom, 0);
        assert_eq!(d.group_of(Panel::Properties), Group::LeftBottom);
        assert_eq!(d.shown(Side::Left), [(Group::LeftTop, Panel::Project), (Group::LeftBottom, Panel::Properties)]);
        assert_eq!(d.open(Group::RightTop), None);
        d.move_panel(Panel::Messages, Group::LeftBottom, 9);
        assert_eq!(d.panels(Group::LeftBottom), [Panel::Properties, Panel::Messages]);
    }

    #[test]
    fn hidden_panels_have_no_button() {
        let mut d = Dock::default();
        d.set_hidden(Panel::Project, true);
        assert!(!d.is_open(Panel::Project), "hiding closes it");
        assert!(!d.bar(Group::LeftTop).contains(&Panel::Project));
        assert!(d.panels(Group::LeftTop).contains(&Panel::Project), "it keeps its place");
        // Drops count the bar's buttons: before Messages, past the hidden Project.
        d.set_hidden(Panel::Activity, true);
        d.move_panel(Panel::Nets, Group::Bottom, 0);
        assert_eq!(d.bar(Group::Bottom), [Panel::Nets, Panel::Messages]);
        d.move_panel(Panel::Overview, Group::Bottom, 2);
        assert_eq!(d.bar(Group::Bottom), [Panel::Nets, Panel::Messages, Panel::Overview]);
        // Its key (or the menu) shows it again.
        d.toggle(Panel::Project);
        assert!(d.is_open(Panel::Project) && !d.is_hidden(Panel::Project));
        // A saved layout without the field, and one with it.
        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(serde_json::from_str::<Dock>(&json).unwrap(), d);
        let old: Dock = serde_json::from_str(r#"{"open": {"left_top": "project"}}"#).unwrap();
        assert!(old.hidden.is_empty());
        let mut d: Dock = serde_json::from_str(r#"{"open": {"left_top": "project"}, "hidden": ["project"]}"#).unwrap();
        d.normalize();
        assert_eq!(d.open(Group::LeftTop), None, "a hidden panel isn't open");
    }

    #[test]
    fn new_windows_show_few_panels() {
        let mut from = Dock::default();
        from.set_size(Side::Right, 350.0);
        let board = Dock::reduced(&from, Some(Panel::Parts));
        assert_eq!(
            board.shown(Side::Right),
            [(Group::RightTop, Panel::Properties), (Group::RightBottom, Panel::Parts)]
        );
        assert!(board.shown(Side::Left).is_empty() && board.shown(Side::Bottom).is_empty());
        assert_eq!(board.bar(Group::RightTop), [Panel::Properties]);
        assert!(board.bar(Group::LeftTop).is_empty());
        assert_eq!(board.right_width, 350.0, "the sizes come along");
        let item = Dock::reduced(&from, None);
        assert_eq!(item.shown(Side::Right), [(Group::RightTop, Panel::Properties)]);
        assert_eq!(item.bar(Group::RightBottom), []);
    }

    #[test]
    fn dock_saves_loads_and_normalizes() {
        let mut d = Dock::default();
        d.toggle(Panel::Messages);
        d.set_size(Side::Left, 310.4);
        d.move_panel(Panel::Nets, Group::LeftBottom, 0);
        let json = serde_json::to_string(&d).unwrap();
        let back: Dock = serde_json::from_str(&json).unwrap();
        assert_eq!(back, d);
        assert_eq!(back.left_width, 310.0);
        // A file from an older version: missing panels go to their default group,
        // duplicates and open panels of other groups are dropped.
        let mut old: Dock = serde_json::from_str(
            r#"{"groups": {"left_top": ["project", "nets"], "right_top": ["nets", "properties"]},
                "open": {"right_top": "nets"}, "left_split": 7}"#,
        )
        .unwrap();
        old.normalize();
        // (The Chat and Git panels, newer than the file, join their default group at the end.)
        let left: Vec<Panel> =
            [Panel::Project, Panel::Nets, Panel::Chat, Panel::Git].into_iter().filter(|p| p.available()).collect();
        assert_eq!(old.panels(Group::LeftTop), left, "the first place wins");
        assert_eq!(old.panels(Group::RightTop)[..2], [Panel::Properties, Panel::BoardSetup]);
        assert!(old.panels(Group::Bottom).contains(&Panel::Messages));
        let placed: usize = Group::ALL.iter().map(|&g| old.panels(g).len()).sum();
        assert_eq!(placed, Panel::ALL.iter().filter(|p| p.available()).count(), "every panel once");
        // The Tool settings panel is gone (its settings show in Properties): a saved
        // layout with it still loads, without it.
        let mut gone: Dock = serde_json::from_str(
            r#"{"groups": {"right_top": ["properties", "tool_settings"]}, "open": {"right_top": "tool_settings"}}"#,
        )
        .unwrap();
        gone.normalize();
        assert_eq!(gone.group_of(Panel::Properties), Group::RightTop);
        assert!(!Group::ALL.iter().any(|&g| gone.panels(g).contains(&Panel::ToolSettings)));
        assert_eq!(gone.open(Group::RightTop), None);
        // The browser's Files panel isn't the desktop's.
        let mut web: Dock =
            serde_json::from_str(r#"{"groups": {"left_bottom": ["files"]}, "open": {"left_bottom": "files"}}"#)
                .unwrap();
        web.normalize();
        assert!(!web.panels(Group::LeftBottom).contains(&Panel::Files) && web.open(Group::LeftBottom).is_none());

        // A panel open by default opens when a layout first gets it, unless its group
        // shows another: here Project, by taking it out of a saved layout.
        let mut saved = Dock::default();
        saved.groups.get_mut(&Group::LeftTop).unwrap().retain(|p| *p != Panel::Project);
        saved.open.clear();
        saved.normalize();
        assert_eq!(saved.open(Group::LeftTop), Some(Panel::Project));
        let mut busy = Dock::default();
        busy.groups.get_mut(&Group::LeftTop).unwrap().retain(|p| *p != Panel::Project);
        busy.move_panel(Panel::Nets, Group::LeftTop, 0);
        busy.show(Panel::Nets);
        busy.normalize();
        assert_eq!(busy.open(Group::LeftTop), Some(Panel::Nets), "the group's own choice stays");
        assert_eq!(old.open(Group::RightTop), None);
        assert_eq!(old.left_split, 0.85);
    }

    #[test]
    fn drops_go_before_the_button_below() {
        let button = |y: f32| egui::Rect::from_min_size(egui::pos2(0.0, y), egui::vec2(28.0, 28.0));
        let zones = [
            DropZone {
                group: Group::LeftTop,
                rect: egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(28.0, 64.0)),
                buttons: vec![button(0.0), button(32.0)],
            },
            DropZone {
                group: Group::LeftBottom,
                rect: egui::Rect::from_min_max(egui::pos2(0.0, 80.0), egui::pos2(28.0, 92.0)),
                buttons: vec![],
            },
        ];
        assert_eq!(drop_target(&zones, egui::pos2(14.0, 5.0)), Some((Group::LeftTop, 0)));
        assert_eq!(drop_target(&zones, egui::pos2(14.0, 30.0)), Some((Group::LeftTop, 1)));
        assert_eq!(drop_target(&zones, egui::pos2(14.0, 60.0)), Some((Group::LeftTop, 2)));
        assert_eq!(drop_target(&zones, egui::pos2(14.0, 86.0)), Some((Group::LeftBottom, 0)), "empty group");
        assert_eq!(drop_target(&zones, egui::pos2(14.0, 300.0)), Some((Group::LeftBottom, 0)), "nearest group");
        assert_eq!(drop_target(&zones, egui::pos2(300.0, 30.0)), None, "far from any bar");
    }

    #[test]
    fn overflow_keeps_the_panel_size() {
        // Shows a 300 pt panel whose content wants 400 pt; returns the panel's width.
        let width = |clip: bool| {
            let ctx = egui::Context::default();
            let mut width = 0.0;
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 600.0))),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    let wide = |ui: &mut egui::Ui| {
                        ui.allocate_exact_size(egui::vec2(400.0, 20.0), egui::Sense::hover());
                    };
                    let panel = egui::Panel::right("p").resizable(true).default_size(300.0).size_range(100.0..=700.0);
                    let r = panel.show(ui, |ui| if clip { fixed_size(ui, wide) } else { wide(ui) });
                    width = r.response.rect.width();
                });
                out.textures_delta.clear();
            }
            width
        };
        assert!(width(false) > 400.0, "egui grows the panel to fit overflowing content");
        assert_eq!(width(true), 300.0);
    }

    #[test]
    fn unseen_problems() {
        let mut u = Unseen::default();
        let (a, b, c) = (problem_key("s", "a"), problem_key("s", "b"), problem_key("d", "a"));
        u.update([a, b], false);
        assert_eq!((u.new, u.total), (2, 2));
        u.update([a, b], true);
        assert_eq!(u.new, 0, "seen while the panel is open");
        u.update([a, b, c], false);
        assert_eq!((u.new, u.total), (1, 3), "only the new one counts");
        u.update([b, c], false);
        assert_eq!(u.new, 1);
        u.update([a, b, c], false);
        assert_eq!(u.new, 2, "a went away and came back");
        u.update([], false);
        assert_eq!((u.new, u.total), (0, 0));
    }
}
