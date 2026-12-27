//! Schematic tool bar and tool settings (right panel).

use model::{EntryDir, LabelKind, LabelShape};
use view::DocCore;
use view::bend::Corners;
use view::drawing::Draw;
use view::sch_tools::{POWER_NAMES, SchPlacer, SchTool};

use crate::fields::{self, grid, label, row};
use crate::icons::Icon;
use crate::keymap::{Action, Keymap};
use crate::toolbar::{self, ToolButton};

const LABEL_SIDES: [&str; 4] = ["0°", "90°", "180°", "270°"];

/// A tool bar button: a tool, or Run (simulation).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Tool(SchTool),
    Run,
}

/// Floating tool bar over the schematic canvas. With `sim` (the Simulation
/// panel or tab is open) a group with the Probe tool and Run. Returns what was clicked.
pub fn toolbar(ui: &mut egui::Ui, canvas: egui::Rect, sch: &SchPlacer, keymap: &Keymap, sim: bool) -> Option<Pick> {
    let b =
        |tool, icon, about, action| ToolButton::new(Pick::Tool(tool), icon, SchTool::label(tool), about, Some(action));
    let select = [b(
        SchTool::Select,
        Icon::Select,
        "Select, move and edit symbols, wires and labels. Drag a box to select several.",
        Action::ToolSelect,
    )];
    let draw = [
        b(SchTool::Wire, Icon::Wire, "Draw wires between pins.", Action::SchWire),
        b(
            SchTool::Bus,
            Icon::Bus,
            "Draw a bus: groups signals, named by a label like D[0..7] on it. Never connects by itself.",
            Action::SchBus,
        ),
        b(
            SchTool::BusEntry,
            Icon::BusEntry,
            "Place a bus entry: a signal's wire leaves the bus here and connects by its label.",
            Action::SchBusEntry,
        ),
        b(
            SchTool::Straighten,
            Icon::Straighten,
            "Tidy up wires and buses: click a wire, or drag a box over several.",
            Action::ToolStraighten,
        ),
        b(SchTool::Power, Icon::Power, "Place a power port (GND, +3V3, ...): connects to its net.", Action::SchPower),
        toolbar::group(
            "Labels and flags",
            vec![
                b(SchTool::Label, Icon::Label, "Name a net: local, global or hierarchical labels.", Action::SchLabel),
                b(
                    SchTool::NoConnect,
                    Icon::NoConnect,
                    "Mark a pin as unconnected on purpose with a no-connect flag.",
                    Action::SchNoConnect,
                ),
                b(
                    SchTool::PowerFlag,
                    Icon::PowerFlag,
                    "Mark a net as powered from elsewhere (a connector, a supply) with a power flag.",
                    Action::SchPowerFlag,
                ),
            ],
        ),
        b(SchTool::Junction, Icon::Junction, "Connect crossing wires with a junction dot.", Action::SchJunction),
        b(SchTool::Text, Icon::Text, "Write a free text: a note on the sheet.", Action::SchText),
        toolbar::draw_tools(
            |d| Pick::Tool(SchTool::Draw(d)),
            [Action::SchLine, Action::SchRect, Action::SchCircle, Action::SchArc, Action::SchPolygon],
            "Draw lines on the sheet, solid or dashed. Drawings connect nothing.",
        ),
        ToolButton::new(
            Pick::Tool(SchTool::Image),
            Icon::Image,
            "Image",
            "Place an SVG image (a logo) on the sheet, in the frame's colour.",
            None,
        ),
    ];
    let simulation = [
        b(
            SchTool::Probe,
            Icon::Probe,
            "Click wires and pins to plot their voltages and currents in the simulation.",
            Action::SchProbe,
        ),
        ToolButton::new(
            Pick::Run,
            Icon::Play,
            "Run simulation",
            "Run the analysis the Simulation panel shows.",
            Some(Action::RunSimulation),
        ),
    ];
    let place = [ToolButton::new(
        Pick::Tool(SchTool::Place),
        Icon::Place,
        "Place",
        "Placing a part from the library. Esc stops.",
        None,
    )];
    let placing: &[ToolButton<Pick>] = if sch.tool() == SchTool::Place { &place } else { &[] };
    let sim: &[ToolButton<Pick>] = if sim || sch.tool() == SchTool::Probe { &simulation } else { &[] };
    let id = crate::ids::unique("sch_toolbar");
    let current = Pick::Tool(sch.tool());
    let (chosen, _) = toolbar::strip(ui, canvas, id, &[&select, &draw, sim, placing], current, keymap);
    chosen.filter(|&t| t != Pick::Tool(SchTool::Place))
}

/// Settings of the active tool.
pub fn settings(ui: &mut egui::Ui, sch: &mut SchPlacer, doc: &DocCore) {
    let tool = sch.tool();
    // The subject line goes on top, drawn last: it shows the help the tool sets below.
    let header = fields::reserve_subject(ui);
    let mut help: Option<String> = None;
    let s = &mut sch.settings;
    match tool {
        SchTool::Select => {}
        SchTool::Probe => {
            help = Some(
                ("Click a wire, label or junction to plot its net's voltage, drag from one net to another for \
             the voltage between them, click the body of a pin to plot the current into it, Alt-click a \
             part for its power. Clicking a probed one removes it. Probes go to the analysis the \
             Simulation panel shows if it's a sweep, else to the first transient, AC or DC sweep.")
                    .to_string(),
            )
        }
        SchTool::Image => {
            if let Some(image) = &mut sch.image {
                grid(ui, "sch_tool", |ui| image_rows(ui, image));
            }
            help = Some(
                "Click where the image's centre goes. It's drawn in the frame's colour: its dark parts, light \
                 ones cut out of them (Invert in Properties swaps that). R rotates, X mirrors."
                    .into(),
            );
        }
        SchTool::Sheet => {
            let name = sch.new_sheet.as_deref().unwrap_or_default();
            help = Some(format!(
                "Click to place the symbol of sheet \"{name}\" (its top left corner). Its size can be changed in Properties."
            ));
        }
        SchTool::Wire => {
            grid(ui, "sch_tool", |ui| fields::corner_rows(ui, &mut s.corners, &mut s.bend, Corners::WIRE));
            help = Some(
                ("Wires end automatically on pins, wires, labels and junctions. / switches the corner, \
                 Shift+Space the corner style.")
                    .to_string(),
            );
        }
        SchTool::Bus => {
            grid(ui, "sch_tool", |ui| fields::corner_rows(ui, &mut s.corners, &mut s.bend, Corners::WIRE));
            help = Some(
                ("A new bus without a name asks for one when you finish it; the name becomes a label on \
                 the bus: D[0..7], {SDA SCL} or I2C{SDA SCL} (signals I2C.SDA, I2C.SCL).")
                    .to_string(),
            );
        }
        SchTool::BusEntry => {
            grid(ui, "sch_tool", |ui| {
                label(ui, "Direction");
                if let Some(dir) = entry_dir_picker(ui, s.entry) {
                    s.entry = dir;
                }
                ui.end_row();
            });
            help = Some(
                "Click on a bus. Wiring an unnamed net to the entry asks which of the bus's signals it is. R rotates."
                    .into(),
            );
        }
        SchTool::Straighten => {
            grid(ui, "sch_tool", |ui| {
                fields::check_row(ui, "Remove stubs", &mut s.straighten.remove_stubs)
                    .on_hover_text("Delete dead-end wire or bus stubs attached at one end and open at the other.");
                fields::check_row(ui, "Remove loops", &mut s.straighten.remove_loops).on_hover_text(
                    "Delete parallel bypass wires when another path already connects the same endpoints.",
                );
            });
            help = Some(
                "Click a wire or bus to tidy up its run, or drag a box over several (hold Alt for wires \
                 touching the box): the proposal stays up, click a run to leave it out, Enter \
                 applies the rest. Aligns to 90° on the grid with axial \
                 pin exits while keeping everything connected."
                    .to_string(),
            );
        }
        SchTool::Text => {
            grid(ui, "sch_tool", |ui| {
                label(ui, "Size");
                if let (_, Some(v)) = crate::units::drag(ui, s.text_size, model::mm(0.1), model::mm(100.0)) {
                    s.text_size = v;
                }
                ui.end_row();
                label(ui, "Alignment");
                crate::fields::halign_row(ui, &mut s.text_align);
                ui.end_row();
                label(ui, "Rotation");
                if let Some(a) = fields::rotation_combo(ui, "sch_text_rot", s.rotation, LABEL_SIDES) {
                    s.rotation = a;
                }
                ui.end_row();
            });
            help = Some(
                ("Click where the text goes and type. Shift+Enter starts a new line, Enter finishes. R rotates.")
                    .to_string(),
            );
        }
        SchTool::Draw(d) => {
            grid(ui, "sch_tool", |ui| {
                draw_rows(ui, d, &mut s.line_width, &mut s.line, &mut s.fill, &mut s.rect_radius)
            });
            help = Some(format!("{} Drawings are in the frame's colour and connect nothing.", draw_help(d)));
        }
        SchTool::Label => {
            grid(ui, "sch_tool", |ui| {
                label(ui, "Name");
                ui.add(egui::TextEdit::singleline(&mut s.label).desired_width(f32::INFINITY));
                ui.end_row();
                label(ui, "Kind");
                ui.horizontal(|ui| {
                    for kind in [LabelKind::Local, LabelKind::Global, LabelKind::Hierarchical] {
                        ui.selectable_value(&mut s.label_kind, kind, kind.label());
                    }
                });
                ui.end_row();
                if s.label_kind.has_shape() {
                    label(ui, "Shape");
                    fields::combo_box(ui, "label_shape").selected_text(s.shape.label()).show_ui(ui, |ui| {
                        for shape in LabelShape::ALL {
                            ui.selectable_value(&mut s.shape, shape, shape.label());
                        }
                    });
                    ui.end_row();
                }
                label(ui, "Rotation");
                if let Some(a) = fields::rotation_combo(ui, "sch_rot", s.rotation, LABEL_SIDES) {
                    s.rotation = a;
                }
                ui.end_row();
            });
            help = Some(
                (match s.label_kind {
                    LabelKind::Local | LabelKind::Power => {
                        "Same-named labels on this sheet are connected; the net is named /NAME. A trailing \
                         number counts up. On a bus, use a bus name like D[0..7]."
                    }
                    LabelKind::Global => "Same-named global labels are connected on every sheet.",
                    LabelKind::Hierarchical => {
                        "Connects to the same-named pin of this sheet's symbol on the parent sheet."
                    }
                })
                .to_string(),
            );
        }
        SchTool::Power => {
            grid(ui, "sch_tool", |ui| {
                label(ui, "Net");
                ui.add(egui::TextEdit::singleline(&mut s.power).desired_width(f32::INFINITY));
                ui.end_row();
                label(ui, "");
                // Explicit rows: a wrapped layout in a grid cell gets the height of one.
                ui.vertical(|ui| {
                    for names in POWER_NAMES.chunks(4) {
                        ui.horizontal(|ui| {
                            for &name in names {
                                if ui.selectable_label(s.power == name, name).clicked() {
                                    s.power = name.to_string();
                                }
                            }
                        });
                    }
                });
                ui.end_row();
                label(ui, "Style");
                if let Some(style) = fields::power_style_combo(ui, "power_style", s.power_style, &s.power) {
                    s.power_style = style;
                }
                ui.end_row();
                label(ui, "Rotation");
                if let Some(a) = fields::rotation_combo(ui, "sch_rot", s.rotation, LABEL_SIDES) {
                    s.rotation = a;
                }
                ui.end_row();
            });
        }
        SchTool::Junction => help = Some("Connects crossing wires. T-connections and pins don't need one.".into()),
        SchTool::NoConnect => {
            help = Some(
                ("Click a pin end that stays unconnected on purpose: it is no longer reported as unconnected. \
             The flag moves and is deleted with its symbol.")
                    .to_string(),
            )
        }
        SchTool::PowerFlag => {
            help = Some(
                ("Click a wire or pin whose net is powered from outside the schematic (a connector, a supply): \
                 its power inputs and inputs count as driven. On a pin end, the flag moves and is deleted with \
                 its symbol.")
                    .to_string(),
            );
            grid(ui, "sch_tool", |ui| {
                label(ui, "Rotation");
                if let Some(a) = fields::rotation_combo(ui, "sch_rot", s.rotation, ["Up", "Left", "Down", "Right"]) {
                    s.rotation = a;
                }
                ui.end_row();
            });
        }
        SchTool::Place => {
            let Some(pl) = sch.placing else { return };
            let project = doc.project();
            let Some(part) = project.library.parts.get(pl.part) else { return };
            grid(ui, "sch_tool", |ui| {
                row(ui, "Part", part.name.clone());
                if part.units.len() > 1 {
                    let unit = part.units.get(pl.unit as usize).map_or(String::new(), |u| u.name.clone());
                    let refdes = pl
                        .component
                        .and_then(|c| project.schematic.components.get(c))
                        .map_or(format!("new {}?", part.prefix), |c| c.refdes.clone());
                    row(ui, "Unit", format!("{unit} ({} of {}) · {refdes}", pl.unit + 1, part.units.len()));
                }
                label(ui, "Rotation");
                if let Some(a) = fields::rotation_combo(ui, "sch_rot", s.rotation, LABEL_SIDES) {
                    s.rotation = a;
                }
                ui.end_row();
                label(ui, "Mirror");
                ui.checkbox(&mut s.mirror, "");
                ui.end_row();
            });
            help = Some("Each click places a part; multi-unit parts place their units one after another.".into());
        }
    }
    fields::draw_subject(ui, header, &format!("{} tool", tool.label()), help.as_deref());
}

/// Four buttons showing the bus entry directions (`current` `None`: several entries
/// differ). Returns a newly picked one.
pub fn entry_dir_picker(ui: &mut egui::Ui, current: impl Into<Option<EntryDir>>) -> Option<EntryDir> {
    let current = current.into();
    let mut picked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for dir in EntryDir::ALL {
            let (rect, r) = ui.allocate_exact_size(egui::vec2(26.0, 22.0), egui::Sense::click());
            let selected = current == Some(dir);
            let v = ui.style().interact_selectable(&r, selected);
            ui.painter().rect_filled(rect, 4.0, v.weak_bg_fill);
            // The diagonal, from the bus end (dot) towards the wire end; y up like the canvas.
            let o = dir.offset();
            let d = egui::vec2(o.x.signum() as f32, -(o.y.signum() as f32)) * 5.0;
            let c = rect.center();
            let stroke = egui::Stroke::new(2.0, v.fg_stroke.color);
            ui.painter().line_segment([c - d, c + d], stroke);
            ui.painter().circle_filled(c - d, 2.0, v.fg_stroke.color);
            let name = match dir {
                EntryDir::UpRight => "Up right",
                EntryDir::DownRight => "Down right",
                EntryDir::DownLeft => "Down left",
                EntryDir::UpLeft => "Up left",
            };
            if r.on_hover_text(name).clicked() && !selected {
                picked = Some(dir);
            }
        }
    });
    picked
}

/// Rows of the drawing tools (schematic and board): the width, a line's style, whether
/// other shapes are filled.
pub fn draw_rows(
    ui: &mut egui::Ui,
    draw: Draw,
    width: &mut model::Coord,
    style: &mut view::tools::LineStyle,
    fill: &mut bool,
    radius: &mut model::Coord,
) {
    let length = |ui: &mut egui::Ui, v| crate::units::drag(ui, v, fields::MIN_DASH, model::mm(1000.0)).1;
    label(ui, "Width");
    if let (_, Some(v)) = crate::units::drag(ui, *width, 0, model::mm(100.0)) {
        *width = v;
    }
    ui.end_row();
    if draw.can_fill() {
        label(ui, "Filled");
        ui.checkbox(fill, "");
        ui.end_row();
    }
    if draw == Draw::Rect {
        label(ui, "Corner radius");
        if let (_, Some(v)) = crate::units::drag(ui, *radius, 0, model::mm(1000.0)) {
            *radius = v;
        }
        ui.end_row();
    }
    // A filled shape is drawn solid.
    if !(draw.can_fill() && *fill) {
        fields::line_style_rows(ui, &mut style.dashed, &mut style.dash, &mut |ui, v| length(ui, v));
    }
}

/// How to draw with a drawing tool (the tool settings' help).
pub fn draw_help(draw: Draw) -> &'static str {
    match draw {
        Draw::Line => "Click the points of the line. Click the last point again or press Esc to finish.",
        Draw::Rect => "Click two opposite corners.",
        Draw::Circle => "Click the centre, then a point on the circle.",
        Draw::Arc => {
            "Click the centre and the start; the end follows the pointer around the centre, / goes the \
             other way round. Click to finish."
        }
        Draw::Polygon => "Click the corners. Click the first or last corner again to close it.",
    }
}

/// The file, width and height of the image the Image tool places (in a two-column grid).
/// Width and height keep the image's proportions.
pub fn image_rows(ui: &mut egui::Ui, image: &mut view::image_tool::ImagePlacing) {
    row(ui, "File", image.name.clone());
    let (w, h) = (image.size.w as f64, image.size.h as f64);
    label(ui, "Width");
    if let (_, Some(v)) = crate::units::drag(ui, image.size.w, model::mm(0.1), model::mm(1000.0)) {
        image.size = model::Size { w: v, h: (v as f64 * h / w).round().max(1.0) as model::Coord };
    }
    ui.end_row();
    label(ui, "Height");
    if let (_, Some(v)) = crate::units::drag(ui, image.size.h, model::mm(0.1), model::mm(1000.0)) {
        image.size = model::Size { w: (v as f64 * w / h).round().max(1.0) as model::Coord, h: v };
    }
    ui.end_row();
}
