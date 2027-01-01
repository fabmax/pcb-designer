//! Customizable key bindings.
//!
//! Every keyboard-triggerable action is an [`Action`]. A [`Keymap`] maps actions to any
//! number of [`Shortcut`]s and is (de)serializable, so a settings UI or config file can
//! change it. Shortcuts are written like `"Cmd+Shift+Z"`; `Cmd` is the platform command
//! key (⌘ on macOS, Ctrl elsewhere).

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use egui::{Key, KeyboardShortcut, Modifiers};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    New,
    /// Another window: a second instance of the app with a new project (desktop).
    NewWindow,
    /// The tab worked on moves into a window of its own (of the same project).
    MoveTabToWindow,
    Open,
    Save,
    SaveAs,
    ExportGerber,
    ExportSchematicPdf,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Duplicate,
    SelectAll,
    /// Straighten and clean up selected wire/bus/track chains.
    Straighten,
    Rotate,
    /// Rotate by 45° (the board and footprints; the schematic stays at quarter turns).
    Rotate45,
    Mirror,
    Flip,
    Delete,
    Cancel,
    FitView,
    ToggleCrosshair,
    ToolSelect,
    ToolPin,
    ToolLine,
    ToolRect,
    ToolCircle,
    ToolArc,
    ToolPolygon,
    ToolText,
    ToolMeasure,
    /// Straighten tool (click a wire/track or drag a box).
    ToolStraighten,
    SchWire,
    SchBus,
    SchBusEntry,
    SchLabel,
    SchText,
    SchLine,
    SchRect,
    SchCircle,
    SchArc,
    SchPolygon,
    SchPower,
    SchJunction,
    SchNoConnect,
    SchPowerFlag,
    SchProbe,
    SchFindPart,
    Posture,
    NextCorners,
    RoundCorners,
    MoveToSheet,
    PcbRoute,
    PcbVia,
    PcbOutline,
    PcbZone,
    /// Fill the zones that wait for it, or clear the fills that the next edit would.
    FillZones,
    PcbKeepout,
    PcbCutout,
    ConvertToPolygon,
    CreateArray,
    MeasureClearance,
    PcbText,
    PcbLine,
    PcbRect,
    PcbCircle,
    PcbArc,
    PcbPolygon,
    PcbNextLayer,
    PcbTopLayer,
    PcbBottomLayer,
    /// Cycle how the layers other than the active one show.
    NextLayerFocus,
    /// Cycle the Route tool's mode (highlight collisions, shove, walk around).
    NextRouteMode,
    /// Cycle where L puts the via while routing (pointer, corner, leg start).
    NextViaAt,
    PcbFindPart,
    Settings,
    PanelProject,
    PanelMessages,
    PanelProperties,
    PanelToolSettings,
    PanelBoardSetup,
    PanelSchematicSetup,
    PanelNets,
    PanelGit,
    PanelChat,
    PanelParts,
    PanelActivity,
    PanelOverview,
    PanelSimulation,
    PanelFiles,
    RunSimulation,
    RunAllSimulations,
    GitCommit,
    GitPush,
    GitUpdate,
    StopSimulation,
    ShowSimNetlist,
    ShowSimPlot,
}

/// Who carries an action out ([`Action::scope`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Shows or hides a panel.
    Panel,
    /// The app or the project as a whole, whatever has the keyboard: new, open, the
    /// settings, the exports, simulation runs.
    Global,
    /// The clipboard of what has the keyboard.
    Clipboard,
    /// The editor that has the keyboard (a sheet, the board, a library item, the Gerber
    /// view, a plot). What it leaves goes to the project: undo, save.
    Editor,
}

/// Where an action's shortcut applies. Actions of different contexts may share a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context {
    Library,
    Schematic,
    Board,
}

impl Action {
    pub const ALL: &[Action] = &[
        Action::New,
        Action::NewWindow,
        Action::MoveTabToWindow,
        Action::Open,
        Action::Save,
        Action::SaveAs,
        Action::ExportGerber,
        Action::ExportSchematicPdf,
        Action::Undo,
        Action::Redo,
        Action::Cut,
        Action::Copy,
        Action::Paste,
        Action::Duplicate,
        Action::SelectAll,
        Action::Straighten,
        Action::Rotate,
        Action::Rotate45,
        Action::Mirror,
        Action::Flip,
        Action::Delete,
        Action::Cancel,
        Action::FitView,
        Action::ToggleCrosshair,
        Action::ToolSelect,
        Action::ToolPin,
        Action::ToolLine,
        Action::ToolRect,
        Action::ToolCircle,
        Action::ToolArc,
        Action::ToolPolygon,
        Action::ToolText,
        Action::ToolMeasure,
        Action::ToolStraighten,
        Action::SchWire,
        Action::SchBus,
        Action::SchBusEntry,
        Action::SchLabel,
        Action::SchText,
        Action::SchLine,
        Action::SchRect,
        Action::SchCircle,
        Action::SchArc,
        Action::SchPolygon,
        Action::SchPower,
        Action::SchJunction,
        Action::SchNoConnect,
        Action::SchPowerFlag,
        Action::SchProbe,
        Action::SchFindPart,
        Action::Posture,
        Action::NextCorners,
        Action::RoundCorners,
        Action::MoveToSheet,
        Action::PcbRoute,
        Action::PcbVia,
        Action::PcbOutline,
        Action::PcbZone,
        Action::FillZones,
        Action::PcbKeepout,
        Action::PcbCutout,
        Action::ConvertToPolygon,
        Action::CreateArray,
        Action::MeasureClearance,
        Action::PcbText,
        Action::PcbLine,
        Action::PcbRect,
        Action::PcbCircle,
        Action::PcbArc,
        Action::PcbPolygon,
        Action::PcbNextLayer,
        Action::PcbTopLayer,
        Action::PcbBottomLayer,
        Action::NextLayerFocus,
        Action::NextRouteMode,
        Action::NextViaAt,
        Action::PcbFindPart,
        Action::Settings,
        Action::PanelProject,
        Action::PanelMessages,
        Action::PanelProperties,
        Action::PanelToolSettings,
        Action::PanelBoardSetup,
        Action::PanelSchematicSetup,
        Action::PanelNets,
        Action::PanelChat,
        Action::PanelGit,
        Action::PanelParts,
        Action::PanelActivity,
        Action::PanelOverview,
        Action::PanelSimulation,
        Action::PanelFiles,
        Action::RunSimulation,
        Action::RunAllSimulations,
        Action::GitCommit,
        Action::GitPush,
        Action::GitUpdate,
        Action::StopSimulation,
        Action::ShowSimNetlist,
        Action::ShowSimPlot,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Action::New => "New project",
            Action::NewWindow => "New window",
            Action::MoveTabToWindow => "Move tab to new window",
            Action::Open => "Open project",
            Action::Save => "Save",
            Action::SaveAs => "Save as",
            Action::ExportGerber => "Export Gerber files",
            Action::ExportSchematicPdf => "Export schematic PDF",
            Action::Undo => "Undo",
            Action::Redo => "Redo",
            Action::Cut => "Cut",
            Action::Copy => "Copy",
            Action::Paste => "Paste",
            Action::Duplicate => "Duplicate",
            Action::SelectAll => "Select all",
            Action::Straighten => "Tidy up connection",
            Action::Rotate => "Rotate",
            Action::Rotate45 => "Rotate by 45° (PCB, footprints)",
            Action::Mirror => "Mirror",
            Action::Flip => "Flip side",
            Action::Delete => "Delete",
            Action::Cancel => "Cancel / clear selection",
            Action::FitView => "Fit view",
            Action::ToggleCrosshair => "Show/hide crosshair",
            Action::ToolSelect => "Select tool",
            Action::ToolPin => "Pin / pad tool",
            Action::ToolLine => "Line tool",
            Action::ToolRect => "Rectangle tool",
            Action::ToolCircle => "Circle tool",
            Action::ToolArc => "Arc tool",
            Action::ToolPolygon => "Polygon tool",
            Action::ToolText => "Text tool",
            Action::ToolMeasure => "Measure tool (layouts)",
            Action::ToolStraighten => "Tidy up tool (schematic, PCB)",
            Action::SchWire => "Wire tool (schematic)",
            Action::SchBus => "Bus tool (schematic)",
            Action::SchBusEntry => "Bus entry tool (schematic)",
            Action::SchLabel => "Label tool (schematic)",
            Action::SchText => "Text tool (schematic)",
            Action::SchLine => "Line tool (schematic)",
            Action::SchRect => "Rectangle tool (schematic)",
            Action::SchCircle => "Circle tool (schematic)",
            Action::SchArc => "Arc tool (schematic)",
            Action::SchPolygon => "Polygon tool (schematic)",
            Action::SchPower => "Power port tool (schematic)",
            Action::SchJunction => "Junction tool (schematic)",
            Action::SchNoConnect => "No-connect flag tool (schematic)",
            Action::SchPowerFlag => "Power flag tool (schematic)",
            Action::SchProbe => "Probe tool: plot voltages and currents (schematic)",
            Action::SchFindPart => "Find a part to place (schematic)",
            Action::Posture => "Corner direction (wires, tracks)",
            Action::NextCorners => "Next corner style (wires, tracks)",
            Action::RoundCorners => "Round track corners",
            Action::MoveToSheet => "Move to sheet…",
            Action::PcbRoute => "Route tool (PCB)",
            Action::PcbVia => "Via tool; adds a via while routing (PCB)",
            Action::PcbOutline => "Board outline tool (PCB)",
            Action::PcbZone => "Copper zone tool (PCB)",
            Action::FillZones => "Fill zones, or clear fills that don't update by themselves (PCB)",
            Action::PcbKeepout => "Keepout tool (PCB)",
            Action::PcbCutout => "Cutout tool (PCB)",
            Action::ConvertToPolygon => "Convert to polygon",
            Action::CreateArray => "Create array…",
            Action::MeasureClearance => "Measure clearances or points (PCB)",
            Action::PcbText => "Text tool (PCB)",
            Action::PcbLine => "Line tool (PCB)",
            Action::PcbRect => "Rectangle tool (PCB)",
            Action::PcbCircle => "Circle tool (PCB)",
            Action::PcbArc => "Arc tool (PCB)",
            Action::PcbPolygon => "Polygon tool (PCB)",
            Action::PcbNextLayer => "Next copper layer; adds a via while routing (PCB)",
            Action::PcbTopLayer => "Top copper layer; adds a via while routing (PCB)",
            Action::PcbBottomLayer => "Bottom copper layer; adds a via while routing (PCB)",
            Action::NextLayerFocus => "Other layers: full strength, faded, hidden (PCB)",
            Action::NextRouteMode => "Next routing mode: highlight collisions, shove, walk around (PCB)",
            Action::NextViaAt => "Next via position while routing: pointer, corner, leg start (PCB)",
            Action::PcbFindPart => "Find a board part to place (PCB)",
            Action::Settings => "Settings",
            Action::PanelProject => "Show/hide Project panel",
            Action::PanelMessages => "Show/hide Messages panel",
            Action::PanelProperties => "Show/hide Properties panel",
            Action::PanelToolSettings => "Show/hide Tool settings panel",
            Action::PanelBoardSetup => "Show/hide Board setup panel",
            Action::PanelSchematicSetup => "Show/hide Schematic setup panel",
            Action::PanelNets => "Show/hide Nets panel",
            Action::PanelGit => "Show/hide Git panel",
            Action::PanelChat => "Show/hide Chat panel",
            Action::PanelParts => "Show/hide Parts panel",
            Action::PanelActivity => "Show/hide Agent activity panel",
            Action::PanelOverview => "Show/hide Overview panel",
            Action::PanelSimulation => "Show/hide Simulation panel",
            Action::PanelFiles => "Show/hide Files panel",
            Action::RunSimulation => "Run simulation",
            Action::RunAllSimulations => "Run all simulations",
            Action::GitCommit => "Commit (Git panel)",
            Action::GitPush => "Push",
            Action::GitUpdate => "Update project from its remote",
            Action::StopSimulation => "Stop simulation",
            Action::ShowSimNetlist => "Show SPICE netlist and log",
            Action::ShowSimPlot => "Show simulation output",
        }
    }

    /// Who carries the action out. Every action is sorted here (the one match over all
    /// of them: the compiler asks for a new action's place); the handlers then name
    /// only what they do.
    pub fn scope(self) -> Scope {
        match self {
            Action::PanelProject
            | Action::PanelMessages
            | Action::PanelProperties
            | Action::PanelToolSettings
            | Action::PanelBoardSetup
            | Action::PanelSchematicSetup
            | Action::PanelNets
            | Action::PanelGit
            | Action::PanelChat
            | Action::PanelParts
            | Action::PanelActivity
            | Action::PanelOverview
            | Action::PanelSimulation
            | Action::PanelFiles => Scope::Panel,
            Action::New
            | Action::NewWindow
            | Action::MoveTabToWindow
            | Action::Open
            | Action::ExportGerber
            | Action::ExportSchematicPdf
            | Action::Settings
            | Action::ToggleCrosshair
            | Action::SchFindPart
            | Action::PcbFindPart
            | Action::RunSimulation
            | Action::RunAllSimulations
            | Action::StopSimulation
            | Action::ShowSimNetlist
            | Action::ShowSimPlot
            | Action::GitCommit
            | Action::GitPush
            | Action::GitUpdate => Scope::Global,
            Action::Cut | Action::Copy | Action::Paste | Action::Duplicate => Scope::Clipboard,
            Action::Save
            | Action::SaveAs
            | Action::Undo
            | Action::Redo
            | Action::SelectAll
            | Action::Rotate
            | Action::Rotate45
            | Action::Mirror
            | Action::Flip
            | Action::Delete
            | Action::Cancel
            | Action::FitView
            | Action::ToolSelect
            | Action::ToolPin
            | Action::ToolLine
            | Action::ToolRect
            | Action::ToolCircle
            | Action::ToolArc
            | Action::ToolPolygon
            | Action::ToolText
            | Action::ToolMeasure
            | Action::SchWire
            | Action::SchBus
            | Action::SchBusEntry
            | Action::SchLabel
            | Action::SchText
            | Action::SchLine
            | Action::SchRect
            | Action::SchCircle
            | Action::SchArc
            | Action::SchPolygon
            | Action::SchPower
            | Action::SchJunction
            | Action::SchNoConnect
            | Action::SchPowerFlag
            | Action::SchProbe
            | Action::Posture
            | Action::NextCorners
            | Action::RoundCorners
            | Action::Straighten
            | Action::ToolStraighten
            | Action::MoveToSheet
            | Action::PcbRoute
            | Action::PcbVia
            | Action::PcbOutline
            | Action::PcbZone
            | Action::FillZones
            | Action::PcbKeepout
            | Action::PcbCutout
            | Action::ConvertToPolygon
            | Action::CreateArray
            | Action::MeasureClearance
            | Action::PcbText
            | Action::PcbLine
            | Action::PcbRect
            | Action::PcbCircle
            | Action::PcbArc
            | Action::PcbPolygon
            | Action::PcbNextLayer
            | Action::PcbTopLayer
            | Action::PcbBottomLayer
            | Action::NextLayerFocus
            | Action::NextRouteMode
            | Action::NextViaAt => Scope::Editor,
        }
    }

    /// The only context the action works in (`None`: everywhere, or see [`Self::applies`]).
    pub fn context(self) -> Option<Context> {
        match self {
            Action::ToolPin
            | Action::ToolLine
            | Action::ToolRect
            | Action::ToolCircle
            | Action::ToolArc
            | Action::ToolPolygon
            | Action::ToolText => Some(Context::Library),
            Action::SchWire
            | Action::SchBus
            | Action::SchBusEntry
            | Action::SchLabel
            | Action::SchText
            | Action::SchLine
            | Action::SchRect
            | Action::SchCircle
            | Action::SchArc
            | Action::SchPolygon
            | Action::SchPower
            | Action::SchJunction
            | Action::SchNoConnect
            | Action::SchPowerFlag
            | Action::SchProbe
            | Action::SchFindPart
            | Action::MoveToSheet => Some(Context::Schematic),
            Action::Flip
            | Action::PcbRoute
            | Action::PcbVia
            | Action::PcbOutline
            | Action::PcbZone
            | Action::FillZones
            | Action::PcbKeepout
            | Action::PcbCutout
            | Action::MeasureClearance
            | Action::PcbText
            | Action::PcbLine
            | Action::PcbRect
            | Action::PcbCircle
            | Action::PcbArc
            | Action::PcbPolygon
            | Action::PcbNextLayer
            | Action::PcbTopLayer
            | Action::PcbBottomLayer
            | Action::NextLayerFocus
            | Action::NextRouteMode
            | Action::NextViaAt
            | Action::PcbFindPart
            | Action::RoundCorners => Some(Context::Board),
            _ => None,
        }
    }

    /// Whether this build has the action (the Files panel is the browser's).
    pub fn available(self) -> bool {
        if matches!(self, Action::NewWindow | Action::MoveTabToWindow) {
            return !cfg!(target_arch = "wasm32");
        }
        crate::dock::Panel::of_action(self).is_none_or(|p| p.available())
    }

    fn applies(self, context: Context) -> bool {
        match self {
            // The board flips instead: the key is free there.
            Action::Mirror => context != Context::Board,
            _ => self.context().is_none_or(|c| c == context),
        }
    }

    /// Could both actions be triggered in the same context?
    fn overlaps(self, other: Action) -> bool {
        [Context::Library, Context::Schematic, Context::Board].iter().any(|&c| self.applies(c) && other.applies(c))
    }

    /// Still triggers while a text field has keyboard focus.
    fn works_while_typing(self) -> bool {
        matches!(
            self,
            Action::New
                | Action::NewWindow
                | Action::Open
                | Action::Save
                | Action::SaveAs
                | Action::RunSimulation
                | Action::RunAllSimulations
                | Action::GitCommit
                | Action::GitPush
                | Action::GitUpdate
                | Action::StopSimulation
        ) || crate::dock::Panel::of_action(self).is_some()
    }

    /// Fires repeatedly while the key is held.
    fn repeats(self) -> bool {
        matches!(self, Action::Undo | Action::Redo)
    }
}

/// A key plus exact modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Shortcut {
    pub command: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: Key,
}

impl Shortcut {
    pub const fn key(key: Key) -> Self {
        Shortcut { command: false, shift: false, alt: false, key }
    }

    pub const fn cmd(key: Key) -> Self {
        Shortcut { command: true, shift: false, alt: false, key }
    }

    pub const fn shift(key: Key) -> Self {
        Shortcut { command: false, shift: true, alt: false, key }
    }

    pub const fn cmd_shift(key: Key) -> Self {
        Shortcut { command: true, shift: true, alt: false, key }
    }

    /// Exact match: extra modifiers prevent a match (so Cmd+Z doesn't fire on Cmd+Shift+Z).
    pub fn matches(&self, key: Key, m: Modifiers) -> bool {
        key == self.key && m.command == self.command && m.shift == self.shift && m.alt == self.alt
    }

    /// Like [`Self::matches`], for a punctuation key that takes Shift to type on some
    /// keyboard layouts (`/` on a German one, `.` on a French one): the Shift held for the
    /// character doesn't count.
    fn matches_typed(&self, key: Key, m: Modifiers) -> bool {
        matches!(key, Key::Slash | Key::Period) && m.shift && self.matches(key, Modifiers { shift: false, ..m })
    }

    /// The event egui makes of pressing it. The clipboard shortcuts become the clipboard
    /// events egui-winit makes of them, so text fields still copy and paste.
    pub fn event(self) -> egui::Event {
        if self.command && !self.shift && !self.alt {
            match self.key {
                Key::X => return egui::Event::Cut,
                Key::C => return egui::Event::Copy,
                Key::V => return crate::clipboard::paste(),
                _ => {}
            }
        }
        let mac = cfg!(target_os = "macos");
        let modifiers = egui::Modifiers {
            alt: self.alt,
            shift: self.shift,
            mac_cmd: self.command && mac,
            command: self.command,
            ctrl: self.command && !mac,
        };
        egui::Event::Key { key: self.key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    pub fn to_egui(self) -> KeyboardShortcut {
        let mut m = Modifiers::NONE;
        if self.command {
            m |= Modifiers::COMMAND;
        }
        if self.shift {
            m |= Modifiers::SHIFT;
        }
        if self.alt {
            m |= Modifiers::ALT;
        }
        KeyboardShortcut::new(m, self.key)
    }
}

impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in [(self.command, "Cmd+"), (self.shift, "Shift+"), (self.alt, "Alt+")] {
            if on {
                f.write_str(name)?;
            }
        }
        f.write_str(self.key.name())
    }
}

impl FromStr for Shortcut {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let mut out = Shortcut::key(Key::Escape);
        let parts: Vec<&str> = s.split('+').map(str::trim).collect();
        let (key, mods) = parts.split_last().ok_or("empty shortcut")?;
        for m in mods {
            match m.to_ascii_lowercase().as_str() {
                "cmd" | "command" | "ctrl" | "control" => out.command = true,
                "shift" => out.shift = true,
                "alt" | "option" | "opt" => out.alt = true,
                other => return Err(format!("unknown modifier {other:?} in {s:?}")),
            }
        }
        out.key = Key::from_name(key).ok_or_else(|| format!("unknown key {key:?} in {s:?}"))?;
        Ok(out)
    }
}

impl Serialize for Shortcut {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Shortcut {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?.parse().map_err(serde::de::Error::custom)
    }
}

/// Action → shortcuts. Actions missing from a loaded keymap keep their defaults.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Keymap {
    bindings: BTreeMap<Action, Vec<Shortcut>>,
}

impl Default for Keymap {
    fn default() -> Self {
        use Shortcut as S;
        // The same function has the same key in every editor.
        let bindings = [
            (Action::New, vec![S::cmd(Key::N)]),
            (Action::NewWindow, vec![S::cmd_shift(Key::N)]),
            (Action::MoveTabToWindow, vec![]),
            (Action::Open, vec![S::cmd(Key::O)]),
            (Action::Save, vec![S::cmd(Key::S)]),
            (Action::SaveAs, vec![S::cmd_shift(Key::S)]),
            (Action::ExportGerber, vec![S::cmd_shift(Key::E)]),
            (Action::Undo, vec![S::cmd(Key::Z)]),
            (Action::Redo, vec![S::cmd_shift(Key::Z), S::cmd(Key::Y)]),
            (Action::Cut, vec![S::cmd(Key::X)]),
            (Action::Copy, vec![S::cmd(Key::C)]),
            (Action::Paste, vec![S::cmd(Key::V)]),
            (Action::Duplicate, vec![S::cmd(Key::D)]),
            (Action::CreateArray, vec![S::cmd_shift(Key::D)]),
            (Action::SelectAll, vec![S::cmd(Key::A)]),
            (Action::Rotate, vec![S::key(Key::R)]),
            (Action::Rotate45, vec![S::shift(Key::R)]),
            (Action::Mirror, vec![S::key(Key::X)]),
            (Action::Flip, vec![S::key(Key::F)]),
            (Action::Delete, vec![S::key(Key::Delete), S::key(Key::Backspace)]),
            (Action::Cancel, vec![S::key(Key::Escape)]),
            (Action::FitView, vec![S::key(Key::H), S::key(Key::Home)]),
            (Action::ToggleCrosshair, vec![S::shift(Key::X)]),
            (Action::ToolSelect, vec![S::key(Key::S)]),
            (Action::ToolPin, vec![S::key(Key::P)]),
            (Action::ToolLine, vec![S::key(Key::D)]),
            (Action::ToolRect, vec![S::shift(Key::B)]),
            (Action::ToolCircle, vec![S::key(Key::C)]),
            (Action::ToolArc, vec![S::shift(Key::C)]),
            (Action::ToolPolygon, vec![S::key(Key::G)]),
            (Action::ToolText, vec![S::key(Key::T)]),
            (Action::ToolMeasure, vec![S::key(Key::M)]),
            (Action::ToolStraighten, vec![S::shift(Key::S)]),
            (Action::SchWire, vec![S::key(Key::W)]),
            (Action::SchBus, vec![S::key(Key::B)]),
            (Action::SchBusEntry, vec![S::key(Key::Z)]),
            (Action::SchLabel, vec![S::key(Key::L)]),
            (Action::SchText, vec![S::key(Key::T)]),
            (Action::SchLine, vec![S::key(Key::D)]),
            (Action::SchRect, vec![S::shift(Key::B)]),
            (Action::SchCircle, vec![S::key(Key::C)]),
            (Action::SchArc, vec![S::shift(Key::C)]),
            (Action::SchPolygon, vec![S::key(Key::G)]),
            (Action::SchPower, vec![S::key(Key::P)]),
            (Action::SchFindPart, vec![S::key(Key::A)]),
            (Action::SchJunction, vec![S::key(Key::J)]),
            (Action::SchNoConnect, vec![S::key(Key::Q)]),
            (Action::SchPowerFlag, vec![S::shift(Key::P)]),
            (Action::SchProbe, vec![S::key(Key::O)]),
            (Action::Posture, vec![S::key(Key::Slash)]),
            (Action::NextCorners, vec![S::shift(Key::Space)]),
            (Action::PcbRoute, vec![S::key(Key::X)]),
            (Action::PcbVia, vec![S::key(Key::V)]),
            (Action::PcbOutline, vec![S::key(Key::O)]),
            (Action::PcbZone, vec![S::key(Key::Z)]),
            (Action::FillZones, vec![S::shift(Key::Z)]),
            (Action::PcbKeepout, vec![S::key(Key::K)]),
            (Action::MeasureClearance, vec![S::key(Key::E)]),
            (Action::PcbText, vec![S::key(Key::T)]),
            (Action::PcbLine, vec![S::key(Key::D)]),
            (Action::PcbRect, vec![S::shift(Key::B)]),
            (Action::PcbCircle, vec![S::key(Key::C)]),
            (Action::PcbArc, vec![S::shift(Key::C)]),
            (Action::PcbPolygon, vec![S::key(Key::G)]),
            (Action::PcbNextLayer, vec![S::key(Key::L)]),
            (Action::PcbTopLayer, vec![S::key(Key::PageUp)]),
            (Action::PcbBottomLayer, vec![S::key(Key::PageDown)]),
            (Action::NextLayerFocus, vec![S::shift(Key::H)]),
            (Action::NextRouteMode, vec![S::shift(Key::M)]),
            (Action::NextViaAt, vec![S::shift(Key::A)]),
            (Action::PcbFindPart, vec![S::key(Key::A)]),
            (Action::Settings, vec![S::cmd(Key::Comma)]),
            (Action::PanelProject, vec![S::cmd(Key::Num1)]),
            (Action::PanelMessages, vec![S::cmd(Key::Num3)]),
            (Action::PanelProperties, vec![S::cmd(Key::Num4)]),
            (Action::PanelBoardSetup, vec![S::cmd(Key::Num6)]),
            (Action::PanelOverview, vec![S::cmd(Key::Num7)]),
            (Action::PanelSchematicSetup, vec![S::cmd(Key::Num8)]),
            (Action::PanelNets, vec![S::cmd(Key::Num9)]),
            (Action::PanelGit, vec![S::cmd(Key::Num5)]),
            (Action::PanelChat, vec![S::cmd(Key::J)]),
            (Action::GitCommit, vec![S::cmd(Key::K)]),
            (Action::GitPush, vec![S::cmd_shift(Key::K)]),
            (Action::GitUpdate, vec![S::cmd(Key::T)]),
            (Action::PanelParts, vec![S::cmd(Key::Num0)]),
            (Action::PanelSimulation, vec![S::cmd(Key::Num2)]),
            (Action::RunSimulation, vec![S::cmd(Key::R)]),
            (Action::RunAllSimulations, vec![S::cmd_shift(Key::R)]),
            (Action::StopSimulation, vec![S::cmd(Key::Period)]),
        ];
        Keymap { bindings: bindings.into_iter().collect() }
    }
}

impl Keymap {
    /// Parse a keymap (JSON object `{"undo": ["Cmd+Z"], ...}`) on top of the defaults.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        let custom: Keymap = serde_json::from_str(json)?;
        let mut map = Keymap::default();
        map.bindings.extend(custom.bindings);
        Ok(map)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("keymap serializes")
    }

    /// Replace the shortcuts of an action (empty: unbound).
    pub fn set(&mut self, action: Action, shortcuts: Vec<Shortcut>) {
        self.bindings.insert(action, shortcuts);
    }

    pub fn shortcuts(&self, action: Action) -> &[Shortcut] {
        self.bindings.get(&action).map_or(&[], Vec::as_slice)
    }

    /// The action bound to `key` + `modifiers` in `context`, if any.
    pub fn lookup(&self, key: Key, modifiers: Modifiers, context: Context) -> Option<Action> {
        let find = |matches: fn(&Shortcut, Key, Modifiers) -> bool| {
            let mut bound = self.bindings.iter().filter(|(a, _)| a.applies(context));
            bound.find(|(_, s)| s.iter().any(|s| matches(s, key, modifiers))).map(|(a, _)| *a)
        };
        find(Shortcut::matches).or_else(|| find(Shortcut::matches_typed))
    }

    /// Shortcuts bound to more than one action of the same context.
    pub fn conflicts(&self) -> Vec<(Shortcut, Vec<Action>)> {
        let mut by_shortcut: BTreeMap<String, (Shortcut, Vec<Action>)> = BTreeMap::new();
        for (&action, shortcuts) in &self.bindings {
            for &s in shortcuts {
                by_shortcut.entry(s.to_string()).or_insert((s, Vec::new())).1.push(action);
            }
        }
        by_shortcut
            .into_values()
            .filter(|(_, a)| a.iter().enumerate().any(|(i, x)| a[i + 1..].iter().any(|y| x.overlaps(*y))))
            .collect()
    }

    /// Text for menus, e.g. "⌘⇧Z" on macOS.
    pub fn menu_text(&self, ctx: &egui::Context, action: Action) -> String {
        self.shortcuts(action).first().map_or(String::new(), |s| ctx.format_shortcut(&s.to_egui()))
    }

    /// Actions triggered by this frame's key presses. Matched key events are consumed so
    /// egui widgets don't also react to them.
    pub fn triggered(&self, ctx: &egui::Context, context: Context) -> Vec<Action> {
        let typing = ctx.egui_wants_keyboard_input();
        let text_selected = crate::text_selection::any(ctx);
        let mut actions = Vec::new();
        ctx.input_mut(|i| {
            i.events.retain(|e| {
                // egui turns the platform's clipboard shortcuts into these events.
                let (key, repeat, modifiers) = match e {
                    egui::Event::Key { key, pressed: true, repeat, modifiers, .. } => (key, repeat, modifiers),
                    egui::Event::Cut => (&egui::Key::X, &false, &egui::Modifiers::COMMAND),
                    egui::Event::Copy => (&egui::Key::C, &false, &egui::Modifiers::COMMAND),
                    egui::Event::Paste(_) => (&egui::Key::V, &false, &egui::Modifiers::COMMAND),
                    _ => return true,
                };
                let Some(action) = self.lookup(*key, *modifiers, context) else { return true };
                if (typing && !action.works_while_typing()) || (*repeat && !action.repeats()) {
                    return true;
                }
                // Text in a panel is selected: egui copies that.
                if text_selected && matches!(e, egui::Event::Copy | egui::Event::Cut) {
                    return true;
                }
                actions.push(action);
                false
            });
        });
        if actions.contains(&Action::SelectAll) {
            crate::text_selection::clear(ctx);
        }
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_have_no_conflicts_and_cover_all_actions() {
        let map = Keymap::default();
        assert!(map.conflicts().is_empty());
        // Unbound by default (in a menu).
        let unbound = [
            Action::Straighten,
            Action::RoundCorners,
            Action::MoveToSheet,
            Action::PcbCutout,
            Action::ConvertToPolygon,
            Action::PanelActivity,
            Action::PanelFiles,
            // The panel is gone; the action stays so saved keymaps naming it load.
            Action::PanelToolSettings,
            Action::ShowSimNetlist,
            Action::ShowSimPlot,
            Action::ExportSchematicPdf,
            Action::MoveTabToWindow,
        ];
        for a in Action::ALL.iter().filter(|a| !unbound.contains(a)) {
            assert!(!map.shortcuts(*a).is_empty(), "{a:?} has no default shortcut");
        }
    }

    #[test]
    fn every_action_has_someone_to_carry_it_out() {
        for &a in Action::ALL {
            let panel = crate::dock::Panel::of_action(a).is_some();
            // The Tool settings panel is gone; its action stays for saved keymaps.
            assert_eq!(a.scope() == Scope::Panel, panel || a == Action::PanelToolSettings, "{a:?}");
            let clipboard = matches!(a, Action::Cut | Action::Copy | Action::Paste | Action::Duplicate);
            assert_eq!(a.scope() == Scope::Clipboard, clipboard, "{a:?}");
            // What only one kind of editor has is that editor's to do.
            if a.context().is_some() && !matches!(a, Action::SchFindPart | Action::PcbFindPart) {
                assert_eq!(a.scope(), Scope::Editor, "{a:?}");
            }
        }
        // Saving and undo are the focused editor's first (a library's tab saves its
        // library), the project's otherwise.
        for a in [Action::Save, Action::SaveAs, Action::Undo, Action::Redo] {
            assert_eq!(a.scope(), Scope::Editor);
        }
        for a in [Action::New, Action::Open, Action::Settings, Action::RunSimulation, Action::ExportGerber] {
            assert_eq!(a.scope(), Scope::Global);
        }
    }

    #[test]
    fn exact_modifier_matching() {
        let map = Keymap::default();
        let sch = Context::Schematic;
        assert_eq!(map.lookup(Key::Z, Modifiers::COMMAND, sch), Some(Action::Undo));
        assert_eq!(map.lookup(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT, sch), Some(Action::Redo));
        assert_eq!(map.lookup(Key::R, Modifiers::NONE, sch), Some(Action::Rotate));
        assert_eq!(map.lookup(Key::R, Modifiers::COMMAND, sch), Some(Action::RunSimulation));
        assert_eq!(map.lookup(Key::R, Modifiers::COMMAND | Modifiers::SHIFT, sch), Some(Action::RunAllSimulations));
    }

    #[test]
    fn contexts_share_keys() {
        let map = Keymap::default();
        assert_eq!(map.lookup(Key::P, Modifiers::NONE, Context::Schematic), Some(Action::SchPower));
        assert_eq!(map.lookup(Key::L, Modifiers::NONE, Context::Schematic), Some(Action::SchLabel));
        assert_eq!(map.lookup(Key::L, Modifiers::NONE, Context::Board), Some(Action::PcbNextLayer));
        assert_eq!(map.lookup(Key::X, Modifiers::NONE, Context::Board), Some(Action::PcbRoute));
        for c in [Context::Library, Context::Schematic] {
            assert_eq!(map.lookup(Key::X, Modifiers::NONE, c), Some(Action::Mirror));
            assert_eq!(map.lookup(Key::F, Modifiers::NONE, c), None, "flips on the board only");
        }
        assert_eq!(map.lookup(Key::F, Modifiers::NONE, Context::Board), Some(Action::Flip));
        assert_eq!(map.lookup(Key::P, Modifiers::NONE, Context::Library), Some(Action::ToolPin));
        assert_eq!(map.lookup(Key::R, Modifiers::SHIFT, Context::Board), Some(Action::Rotate45));
        assert_eq!(map.lookup(Key::M, Modifiers::SHIFT, Context::Board), Some(Action::NextRouteMode));
        // Same context: a conflict.
        let map = Keymap::from_json(r#"{"sch_wire": ["L"]}"#).unwrap();
        assert_eq!(map.conflicts().len(), 1);
        // A global action clashes with every context.
        let map = Keymap::from_json(r#"{"rotate": ["W"]}"#).unwrap();
        assert_eq!(map.conflicts()[0].1, vec![Action::Rotate, Action::SchWire]);
    }

    #[test]
    fn the_same_function_has_the_same_key_in_every_editor() {
        let map = Keymap::default();
        for same in [
            &[Action::ToolLine, Action::SchLine, Action::PcbLine][..],
            &[Action::ToolRect, Action::SchRect, Action::PcbRect],
            &[Action::ToolCircle, Action::SchCircle, Action::PcbCircle],
            &[Action::ToolArc, Action::SchArc, Action::PcbArc],
            &[Action::ToolPolygon, Action::SchPolygon, Action::PcbPolygon],
            &[Action::ToolText, Action::SchText, Action::PcbText],
            &[Action::SchFindPart, Action::PcbFindPart],
        ] {
            for a in same {
                assert_eq!(map.shortcuts(*a), map.shortcuts(same[0]), "{a:?}");
            }
        }
    }

    #[test]
    fn punctuation_typed_with_shift_still_matches() {
        let map = Keymap::default();
        for c in [Context::Library, Context::Schematic, Context::Board] {
            for m in [Modifiers::NONE, Modifiers::SHIFT] {
                assert_eq!(map.lookup(Key::Slash, m, c), Some(Action::Posture));
            }
        }
        let cmd_shift = Modifiers::COMMAND | Modifiers::SHIFT;
        assert_eq!(map.lookup(Key::Period, cmd_shift, Context::Board), Some(Action::StopSimulation));
        // A binding with Shift of its own comes first; letters stay exact.
        let map = Keymap::from_json(r#"{"rotate": ["Shift+Slash"]}"#).unwrap();
        assert_eq!(map.lookup(Key::Slash, Modifiers::SHIFT, Context::Board), Some(Action::Rotate));
        assert_eq!(map.lookup(Key::Slash, Modifiers::NONE, Context::Board), Some(Action::Posture));
        assert_eq!(map.lookup(Key::G, Modifiers::SHIFT, Context::Board), None);
    }

    #[test]
    fn parse_and_print() {
        let s: Shortcut = "Cmd+Shift+Z".parse().unwrap();
        assert_eq!(s, Shortcut::cmd_shift(Key::Z));
        assert_eq!(s.to_string(), "Cmd+Shift+Z");
        assert_eq!("ctrl+alt+Delete".parse::<Shortcut>().unwrap().to_string(), "Cmd+Alt+Delete");
        assert!("Hyper+Z".parse::<Shortcut>().is_err());
        assert!("Cmd+NoSuchKey".parse::<Shortcut>().is_err());
    }

    #[test]
    fn json_overrides_keep_other_defaults() {
        let map = Keymap::from_json(r#"{"rotate": ["Space"], "delete": []}"#).unwrap();
        let b = Context::Board;
        assert_eq!(map.lookup(Key::Space, Modifiers::NONE, b), Some(Action::Rotate));
        assert_eq!(map.lookup(Key::R, Modifiers::NONE, b), None);
        assert_eq!(map.lookup(Key::Delete, Modifiers::NONE, b), None);
        assert_eq!(map.lookup(Key::Z, Modifiers::COMMAND, b), Some(Action::Undo));
        let round = Keymap::from_json(&map.to_json()).unwrap();
        assert_eq!(round, map);
    }
}
