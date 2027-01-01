//! Schematic creation tools driven like the GUI does: hover and click at snapped points.

use editor_core::Command;
use editor_core::query::pin_positions;
use model::builtin::{self, PART_74HC00, PART_OPAMP, PART_RESISTOR};
use model::*;
use view::Document;
use view::drawing::Draw;
use view::sch_tools::{SchGhost, SchPlacer, SchPrompt, SchTool};

fn doc_with(parts: Vec<Id>, library: Library) -> Document {
    let mut doc = Document::new(Project::new("T"));
    doc.execute(Command::import_parts(&library, &parts).unwrap()).unwrap();
    doc
}

fn pin(doc: &Document, symbol: Id, name: &str) -> Point {
    pin_positions(doc.project(), symbol).into_iter().find(|p| p.1 == name).unwrap().2
}

fn symbols(doc: &Document) -> Vec<SymbolInstance> {
    let mut s: Vec<SymbolInstance> = doc.project().schematic.symbols.iter().cloned().collect();
    s.sort_by_key(|s| s.pos.x);
    s
}

#[test]
fn place_wire_and_label_a_circuit() {
    let mut doc = doc_with(vec![PART_RESISTOR], builtin::builtin_library());
    let mut t = SchPlacer::default();

    // Place two resistors with repeated clicks.
    t.place(PART_RESISTOR);
    t.hover(&mut doc, Some(Point::mm(0.0, 0.0)));
    assert!(matches!(t.ghosts()[..], [SchGhost::Symbol { component: None, unit: 0, .. }]));
    t.click(&mut doc, Point::mm(0.0, 0.0)).unwrap();
    t.rotate();
    t.click(&mut doc, Point::mm(20.32, 0.0)).unwrap();
    let s = symbols(&doc);
    assert_eq!(s.len(), 2);
    assert_eq!(s[1].rotation, Angle::DEG90);
    let refdes: Vec<String> = doc.project().schematic.components.iter().map(|c| c.refdes.clone()).collect();
    assert!(refdes.contains(&"R1".to_string()) && refdes.contains(&"R2".to_string()), "{refdes:?}");
    assert!(t.escape(), "Esc leaves the place tool");
    assert_eq!(t.tool(), SchTool::Select);

    // Wire from R1 pin 2 to R2 pin 1: start, then one click on the far pin draws an L
    // and ends the chain there.
    let (a, b) = (pin(&doc, s[0].id, "2"), pin(&doc, s[1].id, "1"));
    assert!(a.x != b.x && a.y != b.y, "needs a corner");
    t.set_tool(SchTool::Wire);
    t.click(&mut doc, a).unwrap();
    assert!(t.in_progress());
    t.hover(&mut doc, Some(b));
    let ghosts = t.ghosts();
    assert_eq!(ghosts.iter().filter(|g| matches!(g, SchGhost::Wire(..))).count(), 2);
    assert!(ghosts.contains(&SchGhost::Target(b)), "the pin is highlighted as a target");
    let placed = t.click(&mut doc, b).unwrap();
    assert!(placed.finished && !t.in_progress());
    assert_eq!(doc.project().schematic.wires.len(), 2);
    let text = doc.current_connectivity().to_text();
    assert_eq!(text, "Net-(R1-2): R1.2 R2.1\n");

    // Labels count up; power ports use the chosen net.
    t.set_tool(SchTool::Label);
    t.settings.label = "IN1".into();
    let p = pin(&doc, s[0].id, "1");
    t.click(&mut doc, p).unwrap();
    assert_eq!(t.settings.label, "IN2");
    t.set_tool(SchTool::Power);
    t.settings.power = "GND".into();
    let p = pin(&doc, s[1].id, "2");
    t.click(&mut doc, p).unwrap();
    let text = doc.current_connectivity().to_text();
    assert!(text.contains("GND: R2.2\n") && text.contains("IN1: R1.1\n"), "{text}");
    assert!(doc.connectivity().unconnected.is_empty());
}

#[test]
fn power_styles_and_no_connect_flags() {
    let mut doc = doc_with(vec![PART_RESISTOR], builtin::builtin_library());
    let mut t = SchPlacer::default();
    t.place(PART_RESISTOR);
    t.click(&mut doc, Point::mm(0.0, 0.0)).unwrap();
    let r1 = symbols(&doc)[0].id;

    // A power port with a chosen glyph.
    t.set_tool(SchTool::Power);
    t.settings.power = "GND".into();
    t.settings.power_style = Some(PowerStyle::Chassis);
    let p = pin(&doc, r1, "1");
    t.hover(&mut doc, Some(p));
    assert!(matches!(&t.ghosts()[..], [SchGhost::Label(l)] if l.power_style() == PowerStyle::Chassis));
    t.click(&mut doc, p).unwrap();
    assert_eq!(doc.project().schematic.labels.iter().next().unwrap().style, Some(PowerStyle::Chassis));

    // A flag on the other pin; a second click there adds nothing.
    t.set_tool(SchTool::NoConnect);
    let p = pin(&doc, r1, "2");
    t.hover(&mut doc, Some(p));
    assert_eq!(t.ghosts(), [SchGhost::NoConnect(p)]);
    t.click(&mut doc, p).unwrap();
    t.click(&mut doc, p).unwrap();
    assert_eq!(doc.project().schematic.no_connects.len(), 1);
    let c = doc.current_connectivity();
    assert!(c.unconnected.is_empty() && c.problems.is_empty(), "{:?}", c.problems);
}

#[test]
fn wire_chain_continues_in_free_space_and_ends_on_double_click() {
    let mut doc = Document::new(Project::new("T"));
    let mut t = SchPlacer::default();
    t.set_tool(SchTool::Wire);
    let pts = [Point::mm(0.0, 0.0), Point::mm(10.16, 0.0), Point::mm(10.16, 10.16)];
    for p in pts {
        assert!(!t.click(&mut doc, p).unwrap().finished);
    }
    assert!(t.in_progress());
    assert!(t.click(&mut doc, pts[2]).unwrap().finished, "clicking the last point again ends the chain");
    assert_eq!(doc.project().schematic.wires.len(), 2);

    // A new wire ending inside an existing one (T connection) ends there.
    t.click(&mut doc, Point::mm(5.08, -5.08)).unwrap();
    let placed = t.click(&mut doc, Point::mm(5.08, 0.0)).unwrap();
    assert!(placed.finished);
    // Posture: leaving the start upwards draws vertical first, / flips it for this leg.
    // (decided by the raw cursor on screen: here a point is 25 µm, 40 points 1 mm)
    t.steer(Point::mm(20.3, 0.05), 2.5e4);
    t.click(&mut doc, Point::mm(20.32, 0.0)).unwrap();
    t.steer(Point::mm(20.4, 1.3), 2.5e4);
    t.hover(&mut doc, Some(Point::mm(20.32, 1.27)));
    t.hover(&mut doc, Some(Point::mm(25.4, 5.08)));
    assert_eq!(t.ghosts()[0], SchGhost::Wire(Point::mm(20.32, 0.0), Point::mm(20.32, 5.08)));
    t.toggle_posture();
    t.hover(&mut doc, Some(Point::mm(25.4, 6.35)));
    assert_eq!(t.ghosts()[0], SchGhost::Wire(Point::mm(20.32, 0.0), Point::mm(25.4, 0.0)));
    // 45° corners and free angle.
    t.settings.corners = view::bend::Corners::Deg45;
    t.hover(&mut doc, Some(Point::mm(30.48, 5.08)));
    assert_eq!(t.ghosts()[0], SchGhost::Wire(Point::mm(20.32, 0.0), Point::mm(25.4, 0.0)));
    assert_eq!(t.next_corners(), Some("Free angle"));
    t.hover(&mut doc, Some(Point::mm(30.48, 6.35)));
    assert_eq!(t.ghosts()[0], SchGhost::Wire(Point::mm(20.32, 0.0), Point::mm(30.48, 6.35)));
    // Esc ends the chain first, then the tool.
    assert!(!t.escape());
    assert_eq!(t.tool(), SchTool::Wire);
    assert!(t.escape());
}

#[test]
fn multi_unit_parts_place_unit_by_unit() {
    // Dual op amp: the built-in op amp with a second unit.
    let mut lib = builtin::builtin_library();
    let mut dual = lib.parts.get(PART_OPAMP).unwrap().clone();
    dual.id = Id::new();
    dual.name = "Dual".into();
    let sym = dual.units[0].symbol;
    dual.units.push(PartUnit { name: "B".into(), symbol: sym });
    let dual_id = dual.id;
    lib.parts.insert(dual);
    let mut doc = doc_with(vec![dual_id], lib);

    let mut t = SchPlacer::default();
    t.place(dual_id);
    t.click(&mut doc, Point::mm(0.0, 0.0)).unwrap();
    let pl = t.placing.unwrap();
    assert_eq!(pl.unit, 1);
    let first = pl.component.expect("next click places unit B of the same component");
    t.hover(&mut doc, Some(Point::mm(20.32, 0.0)));
    assert!(matches!(t.ghosts()[..], [SchGhost::Symbol { component: Some(c), unit: 1, .. }] if c == first));
    t.click(&mut doc, Point::mm(20.32, 0.0)).unwrap();
    // All units placed: the next click starts a new component.
    assert_eq!(t.placing.unwrap().component, None);
    t.click(&mut doc, Point::mm(0.0, 20.32)).unwrap();
    let s = &doc.project().schematic;
    assert_eq!(s.components.len(), 2);
    assert_eq!(s.symbols_of(first).count(), 2);
    assert_eq!(s.symbols.len(), 3);
}

#[test]
fn place_the_remaining_units_later() {
    let mut doc = doc_with(vec![PART_74HC00], builtin::builtin_library());
    let mut t = SchPlacer::default();
    // Two gates, then the placement stops.
    t.place(PART_74HC00);
    t.click(&mut doc, Point::mm(0.0, 0.0)).unwrap();
    t.click(&mut doc, Point::mm(20.32, 0.0)).unwrap();
    let c = t.placing.unwrap().component.unwrap();
    assert!(t.escape());
    assert_eq!(editor_core::erc::unplaced(doc.project(), c), [2, 3, 4]);

    // Delete gate A: the remaining units are A, C, D and the power unit, in that order.
    let a = doc.project().schematic.symbols_of(c).find(|s| s.unit == 0).unwrap().id;
    doc.execute(Command::Delete { ids: vec![ObjectId::Symbol(a)] }).unwrap();
    assert!(t.place_remaining(doc.project(), c));
    assert_eq!(t.tool(), SchTool::Place);
    let mut order = Vec::new();
    for i in 0..4 {
        let pl = t.placing.unwrap();
        assert_eq!(pl.component, Some(c));
        order.push(pl.unit);
        t.click(&mut doc, Point::mm(20.32 * i as f64, 20.32)).unwrap();
    }
    assert_eq!(order, [0, 2, 3, 4]);
    // All placed: back to select, no new component.
    assert_eq!(t.tool(), SchTool::Select);
    assert_eq!(doc.project().schematic.components.len(), 1);
    assert_eq!(doc.project().schematic.symbols_of(c).count(), 5);
    assert!(!t.place_remaining(doc.project(), c), "nothing left");
}

#[test]
fn draw_a_bus_with_entries() {
    let mut doc = Document::new(Project::new("T"));
    let mut t = SchPlacer::default();
    let p = Point::mm;

    // A bus chain continues in free space and ends on another bus.
    t.set_tool(SchTool::Bus);
    t.click(&mut doc, p(0.0, 0.0)).unwrap();
    t.hover(&mut doc, Some(p(0.0, 25.4)));
    assert_eq!(t.ghosts(), vec![SchGhost::Bus(p(0.0, 0.0), p(0.0, 25.4))]);
    assert!(!t.click(&mut doc, p(0.0, 25.4)).unwrap().finished);
    assert!(t.click(&mut doc, p(0.0, 25.4)).unwrap().finished);
    t.click(&mut doc, p(10.16, 10.16)).unwrap();
    t.hover(&mut doc, Some(p(0.0, 10.16)));
    assert!(t.ghosts().contains(&SchGhost::Target(p(0.0, 10.16))), "the bus is a target");
    assert!(t.click(&mut doc, p(0.0, 10.16)).unwrap().finished, "ends on the bus");
    // The branch split the first bus where it ends.
    assert_eq!(doc.project().schematic.bus_wires.len(), 3);
    assert!(doc.project().schematic.wires.is_empty());

    // Entries: R turns them counter-clockwise, X mirrors.
    t.set_tool(SchTool::BusEntry);
    t.hover(&mut doc, Some(p(0.0, 5.08)));
    assert_eq!(t.ghosts(), vec![SchGhost::Entry(p(0.0, 5.08), EntryDir::UpRight), SchGhost::Target(p(0.0, 5.08))]);
    t.rotate();
    assert_eq!(t.settings.entry, EntryDir::UpLeft);
    t.mirror();
    assert_eq!(t.settings.entry, EntryDir::UpRight);
    t.click(&mut doc, p(0.0, 5.08)).unwrap();

    // A wire drawn from the entry's free end ends on the next connection point.
    t.set_tool(SchTool::Wire);
    t.click(&mut doc, p(10.16, 7.62)).unwrap();
    assert!(t.click(&mut doc, p(2.54, 7.62)).unwrap().finished, "ends on the entry");
    t.set_tool(SchTool::Label);
    t.settings.label = "D[0..3]".into();
    t.click(&mut doc, p(0.0, 20.32)).unwrap();
    t.settings.label = "D2".into();
    t.click(&mut doc, p(10.16, 7.62)).unwrap();
    let c = doc.current_connectivity();
    assert_eq!(c.buses.len(), 1);
    assert_eq!(c.buses[0].members, ["D0", "D1", "D2", "D3"]);
    assert!(c.problems.iter().all(|p| p.message.starts_with("Unconnected pin")), "{:?}", c.problems);
    assert_eq!(c.nets.iter().filter(|n| n.named).map(|n| n.name.as_str()).collect::<Vec<_>>(), ["/D2"]);
}

#[test]
fn new_buses_and_signals_leaving_them_ask_for_a_name() {
    let mut doc = doc_with(vec![PART_RESISTOR], builtin::builtin_library());
    let mut t = SchPlacer::default();
    let p = Point::mm;
    let grid = mm(1.27);

    // A finished bus without a name asks for one; the label goes to its middle.
    t.set_tool(SchTool::Bus);
    t.click(&mut doc, p(0.0, 0.0)).unwrap();
    t.click(&mut doc, p(0.0, 22.86)).unwrap();
    assert_eq!(t.take_prompt(&mut doc, grid), None, "still drawing");
    assert!(!t.escape(), "Esc ends the chain");
    let prompt = t.take_prompt(&mut doc, grid).expect("asks for the bus name");
    let sheet = doc.project().schematic.root_sheet().unwrap();
    assert_eq!(prompt, SchPrompt::BusName { sheet, pos: p(0.0, 11.43), rotation: Angle::DEG90 });
    assert_eq!(t.take_prompt(&mut doc, grid), None, "asked once");
    assert!(prompt.label("D0").is_err(), "not a bus name");
    doc.execute(prompt.label(" D[0..3] ").unwrap()).unwrap();
    assert_eq!(doc.current_connectivity().buses[0].name, "D[0..3]");

    // A bus continuing the named one doesn't ask.
    t.click(&mut doc, p(0.0, 22.86)).unwrap();
    t.click(&mut doc, p(10.16, 22.86)).unwrap();
    t.escape();
    assert_eq!(t.take_prompt(&mut doc, grid), None);

    // A wire from a pin to an entry asks for the signal, offering the bus's members.
    t.set_tool(SchTool::BusEntry);
    t.click(&mut doc, p(0.0, 5.08)).unwrap();
    assert_eq!(t.take_prompt(&mut doc, grid), None, "nothing leaves the entry yet");
    t.set_tool(SchTool::Select);
    let r = doc
        .execute(Command::PlacePart {
            part: PART_RESISTOR,
            variant: None,
            sheet: None,
            pos: p(20.32, 7.62),
            rotation: Angle::ZERO,
            mirror: false,
            refdes: None,
            value: None,
        })
        .unwrap()
        .ids()
        .find_map(|id| if let ObjectId::Symbol(s) = id { Some(s) } else { None })
        .unwrap();
    let pin1 = pin(&doc, r, "1");
    t.set_tool(SchTool::Wire);
    t.click(&mut doc, pin1).unwrap();
    assert!(t.click(&mut doc, p(2.54, 7.62)).unwrap().finished);
    let prompt = t.take_prompt(&mut doc, grid).expect("asks for the signal");
    let SchPrompt::EntryNet { bus, members, uses, pos, rotation, .. } = &prompt else { panic!("{prompt:?}") };
    assert_eq!((bus.as_str(), members.len(), uses.as_slice()), ("D[0..3]", 4, &[0, 0, 0, 0][..]));
    assert_eq!((*pos, *rotation), (p(5.08, 7.62), Angle::ZERO), "on the wire, next to the entry");
    doc.execute(prompt.label("D1").unwrap()).unwrap();
    let c = doc.current_connectivity();
    assert!(c.problems.iter().all(|p| p.message.starts_with("Unconnected pin")), "{:?}", c.problems);
    assert_eq!(c.net("/D1").unwrap().pins.len(), 1);

    // An entry placed onto an unnamed wire asks too, now with D1 in use; a named one doesn't.
    t.set_tool(SchTool::Wire);
    t.click(&mut doc, p(2.54, 15.24)).unwrap();
    t.click(&mut doc, p(12.7, 15.24)).unwrap();
    t.escape();
    assert_eq!(t.take_prompt(&mut doc, grid), None, "not on an entry yet");
    t.set_tool(SchTool::BusEntry);
    t.click(&mut doc, p(0.0, 12.7)).unwrap();
    let Some(SchPrompt::EntryNet { uses, .. }) = t.take_prompt(&mut doc, grid) else { panic!("asks") };
    assert_eq!(uses, [0, 1, 0, 0], "D1 is labelled once");
    t.click(&mut doc, p(0.0, 10.16)).unwrap();
    assert_eq!(t.take_prompt(&mut doc, grid), None, "nothing leaves this one");
}

#[test]
fn connecting_tools_snap_to_off_grid_pins_and_wires() {
    let mut doc = doc_with(vec![PART_RESISTOR], builtin::builtin_library());
    let mut t = SchPlacer::default();
    let g = mm(1.27);
    let grid = |p: Point| {
        Point::new((p.x as f64 / g as f64).round() as Coord * g, (p.y as f64 / g as f64).round() as Coord * g)
    };
    // Placed off the grid, so its pins are too.
    t.place(PART_RESISTOR);
    t.click(&mut doc, Point::mm(0.4, 0.3)).unwrap();
    let r = symbols(&doc)[0].id;
    let (p1, p2) = (pin(&doc, r, "1"), pin(&doc, r, "2"));
    assert_ne!(grid(p1), p1);
    let tol = mm(0.5);

    // Near a pin end, a wire snaps onto it; a bus doesn't; Alt (the grid only) is the
    // caller passing the grid point instead.
    t.set_tool(SchTool::Wire);
    let raw = p1 + Point::mm(0.3, 0.2);
    assert_eq!(t.snap(doc.project(), &doc.view(doc.root()), raw, grid(raw), tol), p1);
    let far = p1 + Point::mm(3.0, 3.0);
    assert_eq!(t.snap(doc.project(), &doc.view(doc.root()), far, grid(far), tol), grid(far), "out of reach: the grid");
    t.set_tool(SchTool::Bus);
    assert_eq!(t.snap(doc.project(), &doc.view(doc.root()), raw, grid(raw), tol), grid(raw));

    // A wire from both pins out to the side, off the grid like them.
    t.set_tool(SchTool::Wire);
    // Straight on, away from the part.
    let out = p1 + (p1 - p2);
    let start = t.snap(doc.project(), &doc.view(doc.root()), raw, grid(raw), tol);
    t.click(&mut doc, start).unwrap();
    t.click(&mut doc, out).unwrap();
    t.click(&mut doc, out).unwrap();
    let w = doc.project().schematic.wires.iter().next().unwrap().clone();
    assert!(w.a == p1 || w.b == p1, "the wire starts on the off-grid pin");
    // Near the middle of it: the grid point projected onto the wire, which is on it.
    let mid = Point::new((w.a.x + w.b.x) / 2, (w.a.y + w.b.y) / 2) + Point::mm(0.2, 0.2);
    let on = t.snap(doc.project(), &doc.view(doc.root()), mid, grid(mid), tol);
    assert_ne!(on, grid(mid));
    assert!(editor_core::connectivity::on_segment_inside(on, w.a, w.b));

    // Labels and no-connect flags snap too; free text doesn't.
    t.set_tool(SchTool::NoConnect);
    let near2 = p2 + Point::mm(-0.2, 0.3);
    assert_eq!(t.snap(doc.project(), &doc.view(doc.root()), near2, grid(near2), tol), p2);
    t.set_tool(SchTool::Text);
    assert_eq!(t.snap(doc.project(), &doc.view(doc.root()), near2, grid(near2), tol), grid(near2));
}

#[test]
fn draw_dashed_lines_on_the_frame_layer() {
    let mut doc = Document::new(Project::new("T"));
    let sheet = doc.project().schematic.root_sheet().unwrap();
    let mut t = SchPlacer::default();
    t.set_tool(SchTool::Draw(Draw::Line));
    t.settings.line.dashed = true;
    let (a, b, c) = (Point::mm(10.0, 10.0), Point::mm(30.0, 10.0), Point::mm(30.0, 20.0));
    t.click(&mut doc, a).unwrap();
    t.hover(&mut doc, Some(b));
    assert!(matches!(&t.ghosts()[..], [SchGhost::Shape(Shape::Line { dash: Some(_), .. })]));
    t.click(&mut doc, b).unwrap();
    t.click(&mut doc, c).unwrap();
    // Clicking the last point again ends the chain.
    assert!(t.click(&mut doc, c).unwrap().finished && !t.in_progress());
    let lines: Vec<&SchGraphic> = doc.project().schematic.graphics.iter().collect();
    assert_eq!(lines.len(), 2);
    let dash = Some(t.settings.line.dash);
    assert_eq!(lines[0].shape, Shape::Line { a, b, width: t.settings.line_width, dash });
    assert_eq!(lines[1].sheet, sheet);
    // They connect nothing: no net appears.
    assert!(doc.current_connectivity().netlist().next().is_none());
    // Solid again.
    t.settings.line.dashed = false;
    t.click(&mut doc, a).unwrap();
    t.click(&mut doc, c).unwrap();
    assert!(!t.escape(), "Esc ends the line, the tool stays");
    assert!(!t.in_progress() && t.tool() == SchTool::Draw(Draw::Line));
    let last = doc.project().schematic.graphics.iter().last().unwrap();
    assert!(matches!(last.shape, Shape::Line { dash: None, .. }));
    // Selectable on the sheet's view, by their line.
    let id = ObjectId::SchGraphic(lines_id(&doc, 0));
    let view = doc.view(view::ViewId::Sheet(sheet));
    assert_eq!(view.hit(doc.project(), Point::mm(20.0, 10.05), mm(0.2)), Some(id));
    assert!(view.hit(doc.project(), Point::mm(20.0, 12.0), mm(0.2)).is_none());
}

fn lines_id(doc: &Document, i: usize) -> Id {
    doc.project().schematic.graphics.iter().nth(i).unwrap().id
}

#[test]
fn draw_rectangles_circles_arcs_and_polygons() {
    let mut doc = Document::new(Project::new("T"));
    let mut t = SchPlacer::default();
    let p = Point::mm;
    let shapes = |doc: &Document| doc.project().schematic.graphics.iter().map(|g| g.shape.clone()).collect::<Vec<_>>();

    t.set_tool(SchTool::Draw(Draw::Rect));
    t.settings.fill = true;
    t.click(&mut doc, p(10.0, 10.0)).unwrap();
    t.hover(&mut doc, Some(p(20.0, 15.0)));
    assert!(matches!(&t.ghosts()[..], [SchGhost::Shape(Shape::Rect { fill: true, .. })]));
    // The readout shows the snapped point a click would take.
    assert_eq!(t.position(), Some(p(20.0, 15.0)));
    t.click(&mut doc, p(20.0, 15.0)).unwrap();
    assert!(!t.in_progress());

    t.set_tool(SchTool::Draw(Draw::Circle));
    t.settings.fill = false;
    t.click(&mut doc, p(40.0, 10.0)).unwrap();
    t.click(&mut doc, p(45.0, 10.0)).unwrap();

    // An arc follows the pointer around its centre; / takes the other way round.
    t.set_tool(SchTool::Draw(Draw::Arc));
    t.click(&mut doc, p(60.0, 10.0)).unwrap();
    t.click(&mut doc, p(65.0, 10.0)).unwrap();
    t.hover(&mut doc, Some(p(60.0, 15.0)));
    t.flip_arc();
    t.click(&mut doc, p(60.0, 15.0)).unwrap();

    // Esc drops a polygon half drawn; three corners and a click on the first close one.
    t.set_tool(SchTool::Draw(Draw::Polygon));
    t.click(&mut doc, p(0.0, 0.0)).unwrap();
    assert!(!t.escape() && !t.in_progress());
    for q in [p(0.0, 0.0), p(5.0, 0.0), p(0.0, 5.0)] {
        t.click(&mut doc, q).unwrap();
    }
    assert!(t.in_progress());
    t.click(&mut doc, p(0.0, 0.0)).unwrap();
    assert!(!t.in_progress());

    let s = shapes(&doc);
    assert_eq!(s.len(), 4);
    t.set_tool(SchTool::Select);
    assert_eq!(t.position(), None, "the Select tool shows the pointer");
    t.set_tool(SchTool::Draw(Draw::Polygon));
    assert_eq!(
        s[0],
        Shape::Rect { a: p(10.0, 10.0), b: p(20.0, 15.0), width: mm(0.2), fill: true, dash: None, radius: 0 }
    );
    assert_eq!(s[1], Shape::Circle { center: p(40.0, 10.0), radius: mm(5.0), width: mm(0.2), fill: false, dash: None });
    let Shape::Arc { sweep, .. } = s[2] else { panic!("{:?}", s[2]) };
    assert!((sweep + 270.0).abs() < 1e-6, "the long way round: {sweep}");
    assert!(matches!(&s[3], Shape::Polygon { points, .. } if points.len() == 3));

    // Dashed outlines; a filled shape stays solid.
    t.settings.line.dashed = true;
    t.set_tool(SchTool::Draw(Draw::Circle));
    t.click(&mut doc, p(80.0, 10.0)).unwrap();
    t.click(&mut doc, p(85.0, 10.0)).unwrap();
    t.set_tool(SchTool::Draw(Draw::Rect));
    t.settings.fill = true;
    t.click(&mut doc, p(80.0, 20.0)).unwrap();
    t.click(&mut doc, p(85.0, 25.0)).unwrap();
    // A rounded rectangle.
    t.settings.rect_radius = mm(1.0);
    t.click(&mut doc, p(90.0, 20.0)).unwrap();
    t.click(&mut doc, p(95.0, 25.0)).unwrap();
    let s = shapes(&doc);
    assert_eq!(s[4].dash(), Some(t.settings.line.dash));
    assert!(s[5].filled() && s[5].dash().is_none());
    assert!(matches!(s[5], Shape::Rect { radius: 0, .. }));
    assert!(matches!(s[6], Shape::Rect { radius: 1_000_000, .. }));
}

#[test]
fn local_labels_stay_above_their_wire() {
    let mut doc = Document::new(Project::new("T"));
    let view = view::ViewId::root(doc.project());
    let mut bounds = |degrees: f64| {
        let add = Command::AddLabel {
            sheet: None,
            pos: Point::ZERO,
            name: "NAME".into(),
            kind: LabelKind::Local,
            shape: Default::default(),
            style: None,
            rotation: Angle::deg(degrees),
        };
        let id = doc.execute(add).unwrap().ids().next().unwrap();
        let b = doc.view(view).index.bounds(id).unwrap();
        doc.undo().unwrap();
        b
    };
    let dot = mm(0.3);
    let (right, left) = (bounds(0.0), bounds(180.0));
    assert!(right.min.y >= -dot && right.max.x > mm(3.0), "{right:?}");
    assert!(left.min.y >= -dot && left.min.x < mm(-3.0), "above the wire, running left: {left:?}");
    // Vertical ones read upwards on the wire's left.
    let (up, down) = (bounds(90.0), bounds(270.0));
    assert!(up.max.x <= dot && up.max.y > mm(3.0), "{up:?}");
    assert!(down.max.x <= dot && down.min.y < mm(-3.0), "{down:?}");
}

#[test]
fn backspace_takes_back_wires_and_buses_section_by_section() {
    for tool in [SchTool::Wire, SchTool::Bus] {
        let mut doc = Document::new(Project::new("T"));
        let ends = |doc: &Document| -> Vec<(Point, Point)> {
            let s = &doc.project().schematic;
            let wires = s.wires.iter().map(|w| (w.a, w.b));
            wires.chain(s.bus_wires.iter().map(|w| (w.a, w.b))).collect()
        };
        let mut t = SchPlacer::default();
        t.set_tool(tool);
        t.settings.corners = view::bend::Corners::Deg90;
        t.settings.bend = view::bend::Bend::First;
        let p = |x: f64, y: f64| Point::mm(x * 2.54, y * 2.54);
        assert_eq!(t.step_back(&mut doc), Ok(false));
        t.click(&mut doc, p(0.0, 0.0)).unwrap();
        t.click(&mut doc, p(4.0, 3.0)).unwrap();
        t.click(&mut doc, p(8.0, 3.0)).unwrap();
        assert_eq!(ends(&doc).len(), 3);
        // The straight leg at once, the one with the corner in two steps.
        assert_eq!(t.step_back(&mut doc), Ok(true));
        assert_eq!(ends(&doc), vec![(p(0.0, 0.0), p(4.0, 0.0)), (p(4.0, 0.0), p(4.0, 3.0))]);
        assert_eq!(t.step_back(&mut doc), Ok(true));
        assert_eq!(ends(&doc), vec![(p(0.0, 0.0), p(4.0, 0.0))]);
        // On from the corner, straight ahead: one wire, and back again.
        t.click(&mut doc, p(9.0, 0.0)).unwrap();
        assert_eq!(ends(&doc).len(), 1);
        assert_eq!(t.step_back(&mut doc), Ok(true));
        assert_eq!(ends(&doc), vec![(p(0.0, 0.0), p(4.0, 0.0))]);
        assert_eq!(t.step_back(&mut doc), Ok(true));
        assert!(ends(&doc).is_empty() && t.in_progress());
        assert_eq!(t.step_back(&mut doc), Ok(true));
        assert!(!t.in_progress());
        assert!(t.take_prompt(&mut doc, mm(1.27)).is_none(), "no bus to name");
        assert!(doc.undo().is_none());
    }
}

#[test]
fn backspace_takes_back_sheet_drawings() {
    let mut doc = Document::new(Project::new("T"));
    let mut t = SchPlacer::default();
    t.set_tool(SchTool::Draw(Draw::Line));
    for x in [0.0, 5.0, 10.0] {
        t.click(&mut doc, Point::mm(x, 0.0)).unwrap();
    }
    assert_eq!(t.step_back(&mut doc), Ok(true));
    assert_eq!(doc.project().schematic.graphics.len(), 1);
    t.click(&mut doc, Point::mm(5.0, 5.0)).unwrap();
    let last = doc.project().schematic.graphics.iter().last().unwrap();
    assert!(matches!(last.shape, Shape::Line { a, b, .. } if (a, b) == (Point::mm(5.0, 0.0), Point::mm(5.0, 5.0))));
}
