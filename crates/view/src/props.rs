//! The properties of selected objects (the Properties panel). Each kind of object lists
//! its properties once, as [`Row`]s: the value, how it is edited and how it is set. The
//! panel draws the same rows for one object and for several: [`form`] keeps the rows all
//! of them have, "mixed" where their values differ, and [`set`] sets one on all of them.
//!
//! So a new property is added in one place (`Rows`, below) and several objects share it.
//! One that makes no sense for several says so with [`Own::single`]: a position would
//! stack them, a reference is unique.
//!
//! Reference and value texts whose symbol or footprint is selected too ride along with
//! it and don't count.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use editor_core::{Command, DocCore};
use model::*;

/// A part of the form with a title of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    /// The object's own rows, on top.
    Main,
    /// A sheet's page.
    Page,
    /// The project's title block, the same on all sheets.
    TitleBlock,
    /// The component's simulation settings.
    Simulation,
    /// Its overrides of the model's parameters.
    SimParameters,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    Length(Coord),
    Number(f64),
    Flag(bool),
    Angle(Angle),
    Point(Point),
    /// Width and height. Each is `None` by itself: mixed, or left as it is.
    Size {
        w: Option<Coord>,
        h: Option<Coord>,
    },
    /// The key of one of [`Editor::Choice`]'s options.
    Choice(String),
    /// A length of its own, or the design rule's (`None`).
    Rule(Option<Coord>),
    Dir(EntryDir),
    /// A number with an SI prefix; `None`: not set.
    Si(Option<f64>),
}

/// How a row's value is edited.
#[derive(Clone, Debug, PartialEq)]
pub enum Editor {
    /// Read-only.
    Info,
    Text {
        multiline: bool,
        /// Shown in the empty field.
        hint: String,
    },
    Length {
        min: Coord,
    },
    Number {
        max: f64,
        decimals: usize,
        speed: f64,
        suffix: &'static str,
    },
    /// A check box, with a text beside it (often empty).
    Flag {
        text: String,
    },
    /// Any angle.
    Angle,
    /// Quarter turns, by these names.
    Turns([&'static str; 4]),
    Point,
    /// Width and height, at least `min`.
    Size {
        min: Coord,
    },
    Choice {
        options: Vec<Choice>,
        /// Buttons side by side instead of a menu.
        buttons: bool,
    },
    /// A length that follows the design rule `rule` until it's set.
    Rule {
        rule: Coord,
        min: Coord,
    },
    EntryDir,
    /// A number with an SI prefix and this unit. `empty` is the hint of a value that need
    /// not be set (empty: it must be).
    Si {
        unit: &'static str,
        empty: &'static str,
    },
    /// A name to add, other than the ones taken.
    Add {
        taken: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// Says which choices of several objects are the same one.
    pub key: String,
    pub text: String,
}

/// A property of the selected objects.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub section: Section,
    pub label: Cow<'static, str>,
    pub tip: Option<&'static str>,
    pub editor: Editor,
    /// `None`: the objects' values differ.
    pub value: Option<Value>,
    /// The first object's value (where a drag of differing values starts).
    pub first: Value,
    /// Why it can't be edited right now.
    pub disabled: Option<&'static str>,
    /// Shared by the selected parts only, not by the other selected objects.
    pub of_parts: bool,
    /// Counts an object's rows of the same name (two reference texts on a layer).
    nth: usize,
}

impl Row {
    /// Whether this is the same property as `other`, of another object.
    fn same(&self, other: &Row) -> bool {
        // What tells rows of one label apart: a check box's text, volts and amperes.
        let text = |e: &Editor| match e {
            Editor::Flag { text } => text.clone(),
            Editor::Si { unit, .. } => unit.to_string(),
            _ => String::new(),
        };
        self.section == other.section
            && self.label == other.label
            && self.nth == other.nth
            && text(&self.editor) == text(&other.editor)
    }

    /// Take in the same property of another object; false when the two have no editor in
    /// common (no layer both can be on).
    fn merge(&mut self, other: &Row) -> bool {
        match (&mut self.editor, &other.editor) {
            (Editor::Length { min: a }, Editor::Length { min: b })
            | (Editor::Size { min: a }, Editor::Size { min: b }) => *a = (*a).max(*b),
            (Editor::Choice { options, .. }, Editor::Choice { options: theirs, .. }) => {
                options.retain_mut(|o| {
                    let Some(t) = theirs.iter().find(|t| t.key == o.key) else { return false };
                    if t.text != o.text {
                        o.text = o.key.clone();
                    }
                    true
                });
                if options.is_empty() {
                    return false;
                }
            }
            (Editor::Turns(a), Editor::Turns(b)) => {
                if a != b {
                    *a = DEGREES;
                }
            }
            // Quarter turns suit both.
            (Editor::Turns(a), Editor::Angle) => *a = DEGREES,
            (e @ Editor::Angle, Editor::Turns(_)) => *e = Editor::Turns(DEGREES),
            (Editor::Text { hint: a, .. }, Editor::Text { hint: b, .. }) => {
                if a != b {
                    a.clear();
                }
            }
            (Editor::Add { taken }, Editor::Add { taken: theirs }) => {
                let more: Vec<String> = theirs.iter().filter(|t| !taken.contains(t)).cloned().collect();
                taken.extend(more);
            }
            (a, b) if std::mem::discriminant(a) == std::mem::discriminant(b) => {}
            _ => return false,
        }
        if let (Some(Value::Size { w, h }), Some(Value::Size { w: w2, h: h2 })) = (&mut self.value, &other.value) {
            // Pads of one height may differ in width.
            *w = w.filter(|_| w == w2);
            *h = h.filter(|_| h == h2);
        } else if self.value != other.value {
            self.value = None;
        }
        if self.tip != other.tip {
            self.tip = None;
        }
        self.disabled = self.disabled.or(other.disabled);
        true
    }
}

/// Quarter turns.
pub const DEGREES: [&str; 4] = ["0°", "90°", "180°", "270°"];

/// The changes an edit makes, collected over all the objects.
pub struct Edits<'a> {
    project: &'a Project,
    /// Changed copies, each object once (two symbols may share a component).
    objects: Vec<Object>,
    index: HashMap<ObjectId, usize>,
    title_block: Option<TitleBlock>,
    commands: Vec<Command>,
    /// Why the value can't be set.
    error: Option<String>,
}

impl Edits<'_> {
    /// The commands that set `row` to `value` on everything that has it: `targets` are
    /// the rows of each.
    fn collect(
        doc: &DocCore,
        targets: impl Iterator<Item = Vec<Own>>,
        row: &Row,
        value: &Value,
    ) -> Result<Vec<Command>, String> {
        let mut edits = Edits {
            project: doc.project(),
            objects: Vec::new(),
            index: HashMap::new(),
            title_block: None,
            commands: Vec::new(),
            error: None,
        };
        for own in targets {
            if let Some(set) = own.into_iter().find(|o| o.row.same(row)).and_then(|o| o.set) {
                set(&mut edits, value);
            }
        }
        match edits.error.take() {
            Some(e) => Err(e),
            None => Ok(edits.finish()),
        }
    }

    /// The object `id` to change.
    fn get(&mut self, id: ObjectId) -> Option<&mut Object> {
        let i = match self.index.get(&id) {
            Some(&i) => i,
            None => {
                self.objects.push(self.project.get(id)?);
                self.index.insert(id, self.objects.len() - 1);
                self.objects.len() - 1
            }
        };
        self.objects.get_mut(i)
    }

    fn finish(mut self) -> Vec<Command> {
        let project = self.project;
        self.objects.retain(|o| project.get(o.id()).as_ref() != Some(o));
        let update = (!self.objects.is_empty()).then_some(Command::Update { objects: self.objects });
        let title_block = self
            .title_block
            .filter(|t| *t != project.schematic.title_block())
            .map(|title_block| Command::SetTitleBlock { title_block });
        update.into_iter().chain(title_block).chain(self.commands).collect()
    }
}

type Set = Box<dyn Fn(&mut Edits, &Value)>;

/// A row of one object, with what sets it.
struct Own {
    row: Row,
    single: bool,
    set: Option<Set>,
}

impl Own {
    /// Only for a selection of one object.
    fn single(&mut self) -> &mut Own {
        self.single = true;
        self
    }

    fn tip(&mut self, tip: &'static str) -> &mut Own {
        self.row.tip = Some(tip);
        self
    }

    /// What a text field shows while empty.
    fn hint(&mut self, text: String) {
        if let Editor::Text { hint, .. } = &mut self.row.editor {
            *hint = text;
        }
    }

    fn disabled(&mut self, why: Option<&'static str>) -> &mut Own {
        self.row.disabled = why;
        self
    }
}

/// What the rows of all objects are made from, looked up once.
struct Scope<'a> {
    doc: &'a DocCore,
    project: &'a Project,
    /// The reference and value texts by symbol and footprint.
    texts: HashMap<Id, Vec<ObjectId>>,
    copper: Vec<(LayerId, String)>,
    /// Layers of drawings, texts and images: all but the board outline.
    drawing: Vec<(LayerId, String)>,
}

impl<'a> Scope<'a> {
    fn new(doc: &'a DocCore, ids: &[ObjectId]) -> Scope<'a> {
        let project = doc.project();
        let owners: HashSet<Id> = ids
            .iter()
            .filter_map(|id| if let ObjectId::Symbol(i) | ObjectId::Footprint(i) = id { Some(*i) } else { None })
            .collect();
        let mut texts: HashMap<Id, Vec<ObjectId>> = HashMap::new();
        if !owners.is_empty() {
            for f in project.schematic.fields.iter().filter(|f| owners.contains(&f.symbol)) {
                texts.entry(f.symbol).or_default().push(ObjectId::SymbolField(f.id));
            }
            for f in project.board.fields.iter().filter(|f| owners.contains(&f.footprint)) {
                texts.entry(f.footprint).or_default().push(ObjectId::FootprintField(f.id));
            }
        }
        let layer = |l: &BoardLayer| (l.id, l.name.clone());
        Scope {
            doc,
            project,
            texts,
            copper: project.board.copper_layers().map(layer).collect(),
            drawing: project.board.layers.iter().filter(|l| l.id != LayerId::OUTLINE).map(layer).collect(),
        }
    }

    fn rows(&self, id: ObjectId) -> Vec<Own> {
        let mut r = Rows { scope: self, section: Section::Main, out: Vec::new() };
        r.object(id);
        r.out
    }
}

/// The selected objects that count: without reference and value texts whose symbol or
/// footprint is selected too.
fn counted(project: &Project, ids: &[ObjectId]) -> Vec<ObjectId> {
    let all: HashSet<ObjectId> = ids.iter().copied().collect();
    let owner = |id: ObjectId| match id {
        ObjectId::SymbolField(f) => project.schematic.fields.get(f).map(|f| ObjectId::Symbol(f.symbol)),
        ObjectId::FootprintField(f) => project.board.fields.get(f).map(|f| ObjectId::Footprint(f.footprint)),
        _ => None,
    };
    ids.iter().copied().filter(|&id| owner(id).is_none_or(|o| !all.contains(&o))).collect()
}

fn is_part(id: &ObjectId) -> bool {
    matches!(id, ObjectId::Symbol(_) | ObjectId::Footprint(_))
}

/// The rows of all of `ids`, made by `rows`: one's own, or what several share.
fn shared<T: Copy>(ids: &[T], rows: impl Fn(T) -> Vec<Own>) -> Vec<Row> {
    let [first, rest @ ..] = ids else { return Vec::new() };
    let mut shared: Vec<Row> =
        rows(*first).into_iter().filter(|o| rest.is_empty() || !o.single).map(|o| o.row).collect();
    for &id in rest {
        if shared.is_empty() {
            break;
        }
        let theirs = rows(id);
        shared.retain_mut(|r| theirs.iter().find(|t| r.same(&t.row)).is_some_and(|t| r.merge(&t.row)));
    }
    shared
}

/// The properties to show for the selected objects `ids`. When parts (symbols,
/// footprints) are selected with other objects such as wires, what only the parts share
/// follows, marked [`Row::of_parts`].
pub fn form(doc: &DocCore, ids: &[ObjectId]) -> Vec<Row> {
    let ids = counted(doc.project(), ids);
    let scope = Scope::new(doc, &ids);
    let mut rows = shared(&ids, |id| scope.rows(id));
    let parts: Vec<ObjectId> = ids.iter().copied().filter(is_part).collect();
    if !parts.is_empty() && parts.len() < ids.len() {
        let mut more = shared(&parts, |id| scope.rows(id));
        if let [part] = parts[..] {
            // One part among others: what makes no sense for several isn't shown either.
            let single: Vec<Own> = scope.rows(part).into_iter().filter(|o| o.single).collect();
            more.retain(|r| !single.iter().any(|o| r.same(&o.row)));
        }
        more.retain(|r| !rows.iter().any(|have| have.same(r)));
        rows.extend(more.into_iter().map(|r| Row { of_parts: true, ..r }));
    }
    rows
}

/// Set the property `row` of all of `ids` to `value`: the commands to run as one step
/// (none when nothing changes), or why it can't be set.
pub fn set(doc: &DocCore, ids: &[ObjectId], row: &Row, value: &Value) -> Result<Vec<Command>, String> {
    let ids = counted(doc.project(), ids);
    let scope = Scope::new(doc, &ids);
    let targets = ids.iter().filter(|id| !row.of_parts || is_part(id));
    Edits::collect(doc, targets.map(|&id| scope.rows(id)), row, value)
}

// ---------------------------------------------------------------------------------------
// The properties of each kind of object

/// A setter changing the object `$id` of kind `$kind`.
macro_rules! on {
    ($kind:ident $id:expr, |$o:ident, $v:ident $(: $t:ty)?| $body:expr) => {{
        let id = ObjectId::$kind($id);
        move |e: &mut Edits, $v $(: $t)?| {
            if let Some(Object::$kind($o)) = e.get(id) {
                $body;
            }
        }
    }};
}

// Below the macro it uses.
pub mod sim;

pub mod elem;

/// Collects the rows of one object.
struct Rows<'a> {
    scope: &'a Scope<'a>,
    section: Section,
    out: Vec<Own>,
}

const LOCKED_TIP: &str = "The router never pushes it aside";
const DNP_TIP: &str = "On the board (pads, copper) but not assembled: left out of the BOM and the position file";
const MIN_TEXT: Coord = 100_000;
/// Smallest rectangle side and radius of a drawing.
const MIN_DRAWING: Coord = 10_000;
/// Shortest arc, in degrees.
const MIN_SWEEP: f64 = 0.5;
/// Shortest dash and gap.
pub const MIN_DASH: Coord = 10_000;
/// Least copper around a via's hole.
const RING: Coord = 50_000;
/// The area "Below an area" starts with (10 mm²), in nm².
const ISLAND_AREA: i64 = 10_000_000_000_000;

/// Options whose names say which is which.
fn named<T>(all: impl IntoIterator<Item = T>, name: impl Fn(&T) -> &'static str) -> Vec<(String, String, T)> {
    all.into_iter().map(|t| (name(&t).to_string(), name(&t).to_string(), t)).collect()
}

fn layer_key(l: LayerId) -> String {
    format!("{l:?}")
}

fn layers(list: &[(LayerId, String)]) -> Vec<(String, String, LayerId)> {
    list.iter().map(|(l, name)| (layer_key(*l), name.clone(), *l)).collect()
}

impl Rows<'_> {
    fn push(
        &mut self,
        label: impl Into<Cow<'static, str>>,
        editor: Editor,
        value: Value,
        set: Option<Set>,
    ) -> &mut Own {
        let mut row = Row {
            section: self.section,
            label: label.into(),
            tip: None,
            editor,
            value: Some(value.clone()),
            first: value,
            disabled: None,
            of_parts: false,
            nth: 0,
        };
        while self.out.iter().any(|o| o.row.same(&row)) {
            row.nth += 1;
        }
        self.out.push(Own { row, single: false, set });
        self.out.last_mut().expect("just added")
    }

    fn info(&mut self, label: &'static str, value: Value) {
        self.push(label, Editor::Info, value, None).single();
    }

    fn text(&mut self, label: &'static str, v: &str, set: impl Fn(&mut Edits, String) + 'static) -> &mut Own {
        self.text_editor(label, v, false, set)
    }

    fn text_editor(
        &mut self,
        label: &'static str,
        v: &str,
        multiline: bool,
        set: impl Fn(&mut Edits, String) + 'static,
    ) -> &mut Own {
        let set: Set = Box::new(move |e, v| {
            if let Value::Text(v) = v {
                set(e, v.clone());
            }
        });
        self.push(label, Editor::Text { multiline, hint: String::new() }, Value::Text(v.into()), Some(set))
    }

    fn length(
        &mut self,
        label: &'static str,
        v: Coord,
        min: Coord,
        set: impl Fn(&mut Edits, Coord) + 'static,
    ) -> &mut Own {
        let set: Set = Box::new(move |e, v| {
            if let Value::Length(v) = v {
                // Several objects share the largest minimum, but a caller may ask for less.
                set(e, (*v).max(min));
            }
        });
        self.push(label, Editor::Length { min }, Value::Length(v), Some(set))
    }

    fn number(
        &mut self,
        label: &'static str,
        v: f64,
        editor: Editor,
        set: impl Fn(&mut Edits, f64) + 'static,
    ) -> &mut Own {
        let set: Set = Box::new(move |e, v| {
            if let Value::Number(v) = v {
                set(e, *v);
            }
        });
        self.push(label, editor, Value::Number(v), Some(set))
    }

    fn flag(
        &mut self,
        label: impl Into<Cow<'static, str>>,
        v: bool,
        set: impl Fn(&mut Edits, bool) + 'static,
    ) -> &mut Own {
        self.flag_text(label, "", v, set)
    }

    fn flag_text(
        &mut self,
        label: impl Into<Cow<'static, str>>,
        text: &str,
        v: bool,
        set: impl Fn(&mut Edits, bool) + 'static,
    ) -> &mut Own {
        let set: Set = Box::new(move |e, v| {
            if let Value::Flag(v) = v {
                set(e, *v);
            }
        });
        self.push(label, Editor::Flag { text: text.into() }, Value::Flag(v), Some(set))
    }

    fn angle(&mut self, v: Angle, editor: Editor, set: impl Fn(&mut Edits, Angle) + 'static) -> &mut Own {
        let set: Set = Box::new(move |e, v| {
            if let Value::Angle(v) = v {
                set(e, *v);
            }
        });
        self.push("Rotation", editor, Value::Angle(v), Some(set))
    }

    /// A position: never shared.
    fn point(&mut self, label: &'static str, v: Point, set: impl Fn(&mut Edits, Point) + 'static) -> &mut Own {
        let set: Set = Box::new(move |e, v| {
            if let Value::Point(v) = v {
                set(e, *v);
            }
        });
        self.push(label, Editor::Point, Value::Point(v), Some(set)).single()
    }

    /// A length that overrides the design rule `rule` once it's set.
    fn rule(
        &mut self,
        label: &'static str,
        v: Option<Coord>,
        rule: Coord,
        min: Coord,
        set: impl Fn(&mut Edits, Option<Coord>) + 'static,
    ) -> &mut Own {
        let set: Set = Box::new(move |e, v| {
            if let Value::Rule(v) = v {
                set(e, v.map(|v| v.max(min)));
            }
        });
        self.push(label, Editor::Rule { rule, min }, Value::Rule(v), Some(set))
    }

    fn size(
        &mut self,
        label: &'static str,
        v: Size,
        min: Coord,
        set: impl Fn(&mut Edits, (Option<Coord>, Option<Coord>)) + 'static,
    ) -> &mut Own {
        let set: Set = Box::new(move |e, v| {
            if let Value::Size { w, h } = v {
                set(e, (w.map(|w| w.max(min)), h.map(|h| h.max(min))));
            }
        });
        self.push(label, Editor::Size { min }, Value::Size { w: Some(v.w), h: Some(v.h) }, Some(set))
    }

    /// One of `options` (key, text, value); `current` is a key.
    fn choice<T: Clone + 'static>(
        &mut self,
        label: &'static str,
        current: String,
        options: Vec<(String, String, T)>,
        set: impl Fn(&mut Edits, T) + 'static,
    ) -> &mut Own {
        let shown = options.iter().map(|(key, text, _)| Choice { key: key.clone(), text: text.clone() }).collect();
        let set: Set = Box::new(move |e, v| {
            if let Value::Choice(key) = v
                && let Some((_, _, t)) = options.iter().find(|(k, _, _)| k == key)
            {
                set(e, t.clone());
            }
        });
        self.push(label, Editor::Choice { options: shown, buttons: false }, Value::Choice(current), Some(set))
    }

    fn object(&mut self, id: ObjectId) {
        let p = self.scope.project;
        let Some(object) = p.get(id) else { return };
        match object {
            Object::Symbol(s) => self.symbol(&s),
            Object::Footprint(f) => self.footprint(&f),
            Object::Sheet(s) => self.sheet(&s),
            Object::Wire(w) => self.segment(w.a, w.b),
            Object::BusWire(w) => self.segment(w.a, w.b),
            Object::BusEntry(b) => {
                self.info("Position", Value::Point(b.pos));
                let turn = on!(BusEntry b.id, |o, v| o.dir = v);
                let set: Set = Box::new(move |e, v| {
                    if let Value::Dir(v) = v {
                        turn(e, *v);
                    }
                });
                self.push("Direction", Editor::EntryDir, Value::Dir(b.dir), Some(set));
            }
            Object::NoConnect(n) => self.info("Position", Value::Point(n.pos)),
            Object::PowerFlag(f) => {
                self.info("Position", Value::Point(f.pos));
                let names = Editor::Turns(["Up", "Left", "Down", "Right"]);
                self.angle(f.rotation, names, on!(PowerFlag f.id, |o, v| o.rotation = v));
            }
            Object::Junction(j) => self.info("Position", Value::Point(j.pos)),
            Object::Label(l) => self.label(&l),
            Object::SchText(t) => {
                self.text_editor("Text", &t.text.text, true, on!(SchText t.id, |o, v| o.text.text = v));
                self.length("Size", t.text.size, MIN_TEXT, on!(SchText t.id, |o, v| o.text.size = v));
                self.flag("Bold", t.text.bold, on!(SchText t.id, |o, v| o.text.bold = v));
            }
            Object::SchGraphic(g) => {
                self.shape(&g.shape, move |e, f| {
                    if let Some(Object::SchGraphic(g)) = e.get(id) {
                        f(&mut g.shape);
                    }
                });
            }
            Object::SchImage(i) => {
                self.image(i.image, &i.at, move |e, f| {
                    if let Some(Object::SchImage(i)) = e.get(id) {
                        f(&mut i.at);
                    }
                });
            }
            Object::SymbolField(f) => {
                let c = p.schematic.symbols.get(f.symbol).and_then(|s| p.schematic.components.get(s.component));
                self.info("Text", Value::Text(shown_text(&f.text, c)));
                self.length("Size", f.text.size, MIN_TEXT, on!(SymbolField f.id, |o, v| o.text.size = v));
                self.flag("Bold", f.text.bold, on!(SymbolField f.id, |o, v| o.text.bold = v));
                self.point("Offset", f.text.pos, on!(SymbolField f.id, |o, v| o.text.pos = v));
                let turns = Editor::Turns(DEGREES);
                self.angle(f.text.rotation, turns, on!(SymbolField f.id, |o, v| o.text.rotation = v));
                self.flag("Visible", !f.hidden, on!(SymbolField f.id, |o, v| o.hidden = !v));
            }
            Object::Track(t) => self.track(&t),
            Object::Via(v) => self.via(&v),
            Object::Zone(z) => self.zone(&z),
            Object::Keepout(k) => self.keepout(&k),
            Object::BoardGraphic(g) => {
                // The board outline stays where it is (and nothing moves onto it).
                if g.layer == LayerId::OUTLINE {
                    let name = p.board.layers.iter().find(|l| l.id == g.layer).map(|l| l.name.clone());
                    self.info("Layer", Value::Text(name.unwrap_or_else(|| layer_key(g.layer))));
                } else {
                    self.drawing_layer(g.layer, on!(BoardGraphic g.id, |o, v| o.layer = v));
                }
                self.shape(&g.shape, move |e, f| {
                    if let Some(Object::BoardGraphic(g)) = e.get(id) {
                        f(&mut g.shape);
                    }
                });
            }
            Object::BoardImage(i) => {
                self.drawing_layer(i.layer, on!(BoardImage i.id, |o, v| o.layer = v));
                self.image(i.image, &i.at, move |e, f| {
                    if let Some(Object::BoardImage(i)) = e.get(id) {
                        f(&mut i.at);
                    }
                });
            }
            Object::BoardText(t) => {
                self.text_editor("Text", &t.text.text, true, on!(BoardText t.id, |o, v| o.text.text = v));
                self.drawing_layer(t.layer, on!(BoardText t.id, |o, v| o.layer = v));
                self.length("Size", t.text.size, MIN_TEXT, on!(BoardText t.id, |o, v| o.text.size = v));
                self.flag("Bold", t.text.bold, on!(BoardText t.id, |o, v| o.text.bold = v));
            }
            Object::FootprintField(f) => {
                let c = p.board.footprints.get(f.footprint).and_then(|x| p.schematic.components.get(x.component));
                self.info("Text", Value::Text(shown_text(&f.text, c)));
                let list = named([FootprintLayer::Silkscreen, FootprintLayer::Fabrication], |l| match l {
                    FootprintLayer::Silkscreen => "Silkscreen",
                    _ => "Fabrication",
                });
                let set = on!(FootprintField f.id, |o, v| o.layer = v);
                self.choice("Layer", format!("{:?}", f.layer), list, set);
                self.length("Size", f.text.size, MIN_TEXT, on!(FootprintField f.id, |o, v| o.text.size = v));
                self.flag("Bold", f.text.bold, on!(FootprintField f.id, |o, v| o.text.bold = v));
                self.point("Offset", f.text.pos, on!(FootprintField f.id, |o, v| o.text.pos = v));
                self.angle(f.text.rotation, Editor::Angle, on!(FootprintField f.id, |o, v| o.text.rotation = v));
                self.flag("Visible", !f.hidden, on!(FootprintField f.id, |o, v| o.hidden = !v));
            }
            // Never selected themselves.
            Object::Component(_)
            | Object::LibSymbol(_)
            | Object::LibFootprint(_)
            | Object::LibPart(_)
            | Object::Image(_) => {}
        }
    }

    fn segment(&mut self, a: Point, b: Point) {
        self.info("Start", Value::Point(a));
        self.info("End", Value::Point(b));
        self.info("Length", Value::Length((b - a).length().round() as Coord));
    }

    /// What a symbol and a footprint have from their component.
    fn component(&mut self, component: Id, on_board: bool) {
        let p = self.scope.project;
        let Some(c) = p.schematic.components.get(component) else { return };
        let Some(part) = p.library.parts.get(c.part) else { return };
        let id = c.id;
        self.text("Reference", &c.refdes, move |e, v| {
            e.commands.push(Command::SetComponent { id, refdes: Some(v), value: None, variant: None });
        })
        .single();
        self.text("Value", &c.value, on!(Component id, |o, v| o.value = v));
        // Matched by name, so that different parts share them. On the board a "no
        // footprint" variant would delete the selected footprint.
        let mut options: Vec<(String, String, Id)> = Vec::new();
        let mut current = "?".to_string();
        for v in &part.variants {
            let same = options.iter().filter(|(_, name, _)| *name == v.name).count();
            let key = if same == 0 { v.name.clone() } else { format!("{} ({})", v.name, same + 1) };
            if v.id == c.variant {
                current = key.clone();
            }
            if !on_board || v.footprint.is_some() {
                options.push((key, v.name.clone(), v.id));
            }
        }
        self.choice("Footprint", current, options, on!(Component id, |o, v| o.variant = v));
        if !part.is_board_part() {
            self.flag("Do not populate", c.dnp, on!(Component id, |o, v| o.dnp = v)).tip(DNP_TIP);
        }
    }

    /// Show or hide the reference and value texts of `owner` (hidden ones can't be
    /// clicked).
    fn text_visibility(&mut self, owner: Id) {
        const TIP: &str = "Shown on the canvas";
        let scope = self.scope;
        for &id in scope.texts.get(&owner).into_iter().flatten() {
            match scope.project.get(id) {
                Some(Object::SymbolField(f)) => {
                    let label = format!("{} text", f.label());
                    self.flag(label, !f.hidden, on!(SymbolField f.id, |o, v| o.hidden = !v)).tip(TIP);
                }
                Some(Object::FootprintField(f)) => {
                    let layer = if f.layer == FootprintLayer::Fabrication { " (fab)" } else { "" };
                    let label = format!("{} text{layer}", f.label());
                    self.flag(label, !f.hidden, on!(FootprintField f.id, |o, v| o.hidden = !v)).tip(TIP);
                }
                _ => {}
            }
        }
    }

    fn symbol(&mut self, s: &SymbolInstance) {
        self.component(s.component, false);
        self.point("Position", s.pos, on!(Symbol s.id, |o, v| o.pos = v));
        self.angle(s.rotation, Editor::Turns(DEGREES), on!(Symbol s.id, |o, v| o.rotation = v));
        self.flag("Mirrored", s.mirror, on!(Symbol s.id, |o, v| o.mirror = v));
        self.text_visibility(s.id);
        let p = self.scope.project;
        if let Some(c) = p.schematic.components.get(s.component)
            && let Some(part) = p.library.parts.get(c.part)
        {
            self.simulation(c, part);
        }
    }

    fn footprint(&mut self, f: &FootprintInstance) {
        self.component(f.component, true);
        let (id, axis_x, now) = (ObjectId::Footprint(f.id), f.pos.x, f.side);
        let sides = named([Side::Top, Side::Bottom], |s| if *s == Side::Top { "Top" } else { "Bottom" });
        // In place, with its tracks: more than setting a field.
        self.choice("Side", format!("{:?}", f.side), sides, move |e, side| {
            if side != now {
                e.commands.push(Command::FlipSide { ids: vec![id], axis_x, keep_connected: true });
            }
        });
        let locked = f.locked.then_some("A selected footprint is locked");
        self.point("Position", f.pos, on!(Footprint f.id, |o, v| o.pos = v)).disabled(locked);
        self.angle(f.rotation, Editor::Angle, on!(Footprint f.id, |o, v| o.rotation = v)).disabled(locked);
        self.flag("Locked", f.locked, on!(Footprint f.id, |o, v| o.locked = v));
        self.text_visibility(f.id);
    }

    fn sheet(&mut self, sh: &Sheet) {
        // Unique among the sheets beside it.
        self.text("Name", &sh.name, on!(Sheet sh.id, |o, v: String| o.name = v.trim().to_string())).single();
        if !sh.is_root() {
            self.length("Width", sh.size.w, mm(2.54), on!(Sheet sh.id, |o, v| o.size.w = v));
            // The top edge stays (the pins hang from it): the symbol grows downwards, in
            // whole pin pitches.
            let set = on!(Sheet sh.id, |o, v| {
                let h = Sheet::snap_size(Size { w: o.size.w, h: v }).h;
                o.pos.y += o.size.h - h;
                o.size.h = h;
            });
            self.length("Height", sh.size.h, mm(2.54), set);
            self.info("Position", Value::Point(sh.pos));
        }
        let s = &self.scope.project.schematic;
        let symbols = s.symbols.iter().filter(|y| y.sheet == sh.id).count();
        self.info("Symbols", Value::Text(symbols.to_string()));
        self.info("Sub-sheets", Value::Text(s.children(sh.id).count().to_string()));

        self.section = Section::Page;
        let page = sh.page;
        let custom = match page.size {
            PageSize::Custom { .. } => page.size,
            _ => {
                let d = page.dimensions().unwrap_or(Size::new(mm(297.0), mm(210.0)));
                PageSize::Custom { w: d.w, h: d.h }
            }
        };
        let sizes = [PageSize::None].into_iter().chain(PageSize::NAMED).chain([custom]);
        let set = on!(Sheet sh.id, |o, v| o.page.size = v);
        self.choice("Size", page.size.label().into(), named(sizes, |s| s.label()), set);
        match page.size {
            PageSize::None => {}
            PageSize::Custom { w, h } => {
                let set = on!(Sheet sh.id, |o, v| if let PageSize::Custom { w, .. } = &mut o.page.size { *w = v });
                self.length("Width", w, mm(50.0), set);
                let set = on!(Sheet sh.id, |o, v| if let PageSize::Custom { h, .. } = &mut o.page.size { *h = v });
                self.length("Height", h, mm(50.0), set);
            }
            _ => {
                let name = |p: &bool| if *p { "Portrait" } else { "Landscape" };
                let set = on!(Sheet sh.id, |o, v| o.page.portrait = v);
                self.choice("Orientation", name(&page.portrait).into(), named([false, true], name), set);
            }
        }

        self.section = Section::TitleBlock;
        let tb = s.title_block();
        type Field = fn(&mut TitleBlock) -> &mut String;
        let fields: [(&'static str, &str, bool, Field); 5] = [
            ("Title", &tb.title, false, |t| &mut t.title),
            ("Date", &tb.date, false, |t| &mut t.date),
            ("Revision", &tb.revision, false, |t| &mut t.revision),
            ("Company", &tb.company, false, |t| &mut t.company),
            ("Comment", &tb.comment, true, |t| &mut t.comment),
        ];
        for (label, value, multiline, field) in fields {
            self.text_editor(label, value, multiline, move |e, v| {
                let project = e.project;
                *field(e.title_block.get_or_insert_with(|| project.schematic.title_block())) = v;
            });
        }
    }

    fn label(&mut self, l: &NetLabel) {
        self.text("Name", &l.name, on!(Label l.id, |o, v| o.name = v));
        let set = on!(Label l.id, |o, v| o.kind = v);
        self.choice("Kind", l.kind.label().into(), named(LabelKind::ALL, |k| k.label()), set);
        if l.kind.has_shape() {
            let set = on!(Label l.id, |o, v| o.shape = v);
            self.choice("Shape", l.shape.label().into(), named(LabelShape::ALL, |k| k.label()), set);
        }
        if l.kind == LabelKind::Power {
            let auto = format!("Auto ({})", PowerStyle::for_name(&l.name).label().to_lowercase());
            let mut options = vec![("Auto".to_string(), auto, None)];
            options.extend(named(PowerStyle::ALL, |s| s.label()).into_iter().map(|(k, t, s)| (k, t, Some(s))));
            let current = l.style.map_or("Auto", |s| s.label()).to_string();
            self.choice("Style", current, options, on!(Label l.id, |o, v| o.style = v));
        }
        self.info("Position", Value::Point(l.pos));
    }

    /// A drawing: its geometry, line and fill; `edit` runs a change on the object's shape.
    fn shape(&mut self, shape: &Shape, edit: impl Fn(&mut Edits, &dyn Fn(&mut Shape)) + Clone + 'static) {
        self.geometry(shape, edit.clone());
        let set = edit.clone();
        self.length("Width", shape.stroke_width(), 0, move |e, v| {
            set(e, &|s| match s {
                Shape::Line { width, .. }
                | Shape::Arc { width, .. }
                | Shape::Circle { width, .. }
                | Shape::Rect { width, .. }
                | Shape::Polygon { width, .. } => *width = v,
            })
        })
        .tip("Of the line");
        if let Shape::Circle { fill, .. } | Shape::Rect { fill, .. } | Shape::Polygon { fill, .. } = shape {
            let set = edit.clone();
            self.flag("Filled", *fill, move |e, v| {
                set(e, &|s| {
                    if let Shape::Circle { fill, .. } | Shape::Rect { fill, .. } | Shape::Polygon { fill, .. } = s {
                        *fill = v;
                    }
                })
            });
        }
        if let Shape::Rect { radius, .. } = shape {
            let set = edit.clone();
            self.length("Corner radius", *radius, 0, move |e, v| {
                set(e, &|s| {
                    if let Shape::Rect { radius, .. } = s {
                        *radius = v;
                    }
                })
            });
        }
        // A filled shape is drawn solid.
        if shape.filled() {
            return;
        }
        let name = |d: &bool| if *d { "Dashed" } else { "Solid" };
        let set = edit.clone();
        let own =
            self.choice("Style", name(&shape.dash().is_some()).into(), named([false, true], name), move |e, v| {
                set(e, &|s| {
                    let dash = s.dash_mut();
                    if v != dash.is_some() {
                        *dash = v.then(Dash::default);
                    }
                })
            });
        if let Editor::Choice { buttons, .. } = &mut own.row.editor {
            *buttons = true;
        }
        if let Some(d) = shape.dash() {
            // Both as seen: a dash's round ends count to the dash, not the gap.
            type Field = fn(&mut Dash) -> &mut Coord;
            let fields: [(&'static str, Coord, Field); 2] =
                [("Dash", d.dash, |d| &mut d.dash), ("Gap", d.gap, |d| &mut d.gap)];
            for (label, value, field) in fields {
                let set = edit.clone();
                self.length(label, value, MIN_DASH, move |e, v| {
                    set(e, &|s| {
                        if let Some(d) = s.dash_mut() {
                            *field(d) = v;
                        }
                    })
                });
            }
        }
    }

    /// Where a drawing is (only its own) and how large.
    fn geometry(&mut self, shape: &Shape, edit: impl Fn(&mut Edits, &dyn Fn(&mut Shape)) + Clone + 'static) {
        if let Shape::Line { a, b, .. } | Shape::Rect { a, b, .. } = shape {
            let set = edit.clone();
            self.point("Start", *a, move |e, v| {
                set(e, &|s| {
                    if let Shape::Line { a, .. } | Shape::Rect { a, .. } = s {
                        *a = v;
                    }
                })
            });
            let set = edit.clone();
            self.point("End", *b, move |e, v| {
                set(e, &|s| {
                    if let Shape::Line { b, .. } | Shape::Rect { b, .. } = s {
                        *b = v;
                    }
                })
            });
        }
        if let Shape::Circle { center, radius, .. } | Shape::Arc { center, radius, .. } = shape {
            let set = edit.clone();
            self.point("Center", *center, move |e, v| {
                set(e, &|s| {
                    if let Shape::Circle { center, .. } | Shape::Arc { center, .. } = s {
                        *center = v;
                    }
                })
            });
            let set = edit.clone();
            self.length("Radius", *radius, MIN_DRAWING, move |e, v| {
                set(e, &|s| {
                    if let Shape::Circle { radius, .. } | Shape::Arc { radius, .. } = s {
                        *radius = v;
                    }
                })
            });
        }
        match shape {
            Shape::Rect { a, b, .. } => {
                let r = Rect::from_points(*a, *b);
                self.size("Size", Size::new(r.width(), r.height()), MIN_DRAWING, move |e, (w, h)| {
                    edit(e, &|s| {
                        if let Shape::Rect { a, b, .. } = s {
                            stretch(&mut a.x, &mut b.x, w);
                            stretch(&mut a.y, &mut b.y, h);
                        }
                    })
                })
                .tip("Width and height, measured between the middles of the lines. The lower left corner stays");
            }
            Shape::Arc { start, sweep, .. } => {
                // Drawn either way round, the angles read counterclockwise.
                let (start, sweep) = counterclockwise(*start, *sweep);
                let set = edit.clone();
                self.angle(start, Editor::Angle, move |e, v| {
                    set(e, &|s| {
                        if let Shape::Arc { start, sweep, .. } = s {
                            (*start, *sweep) = (v, sweep.abs());
                        }
                    })
                })
                .tip("Where the arc starts, counterclockwise from the right. Its length stays")
                .row
                .label = "Start angle".into();
                let degrees = Editor::Number { max: 360.0, decimals: 3, speed: 1.0, suffix: "°" };
                self.number("Arc angle", sweep, degrees, move |e, v| {
                    edit(e, &|s| {
                        if let Shape::Arc { start, sweep, .. } = s {
                            (*start, *sweep) = (counterclockwise(*start, *sweep).0, v.clamp(MIN_SWEEP, 360.0));
                        }
                    })
                })
                .tip("How far it goes round, counterclockwise from the start angle");
            }
            Shape::Polygon { points, .. } => self.info("Points", Value::Text(points.len().to_string())),
            Shape::Line { .. } | Shape::Circle { .. } => {}
        }
    }

    /// An image's placement; width and height keep its proportions.
    fn image(
        &mut self,
        image: Id,
        at: &Placement,
        edit: impl Fn(&mut Edits, &dyn Fn(&mut Placement)) + Clone + 'static,
    ) {
        let name = self.scope.project.images.get(image).map_or("?".into(), |f| f.name.clone());
        self.info("File", Value::Text(name));
        let set = edit.clone();
        self.point("Position", at.pos, move |e, v| set(e, &|at| at.pos = v));
        let set = edit.clone();
        self.length("Width", at.size.w, 10_000, move |e, v| {
            set(e, &|at| {
                let h = (v as f64 * at.size.h as f64 / at.size.w as f64).round().max(1.0) as Coord;
                at.size = Size { w: v, h };
            })
        });
        let set = edit.clone();
        self.length("Height", at.size.h, 10_000, move |e, v| {
            set(e, &|at| {
                let w = (v as f64 * at.size.w as f64 / at.size.h as f64).round().max(1.0) as Coord;
                at.size = Size { w, h: v };
            })
        });
        let set = edit.clone();
        self.angle(at.rotation, Editor::Angle, move |e, v| set(e, &|at| at.rotation = v));
        let set = edit.clone();
        self.flag("Mirrored", at.mirror, move |e, v| set(e, &|at| at.mirror = v));
        self.flag("Invert", at.invert, move |e, v| edit(e, &|at| at.invert = v))
            .tip("Draw the light parts instead of the dark ones");
    }

    fn drawing_layer(&mut self, layer: LayerId, set: impl Fn(&mut Edits, LayerId) + 'static) {
        let list = layers(&self.scope.drawing);
        self.choice("Layer", layer_key(layer), list, set);
    }

    fn copper_layer(&mut self, layer: LayerId, set: impl Fn(&mut Edits, LayerId) + 'static) {
        let list = layers(&self.scope.copper);
        self.choice("Layer", layer_key(layer), list, set);
    }

    fn track(&mut self, t: &Track) {
        self.copper_layer(t.layer, on!(Track t.id, |o, v| o.layer = v));
        let min = self.scope.project.board.rules.min_track_width;
        self.length("Width", t.width, min, on!(Track t.id, |o, v| o.width = v));
        self.info("Start", Value::Point(t.a));
        self.info("End", Value::Point(t.b));
        if let Some(Shape::Arc { radius, sweep, .. }) = t.arc() {
            self.info("Radius", Value::Length(radius));
            self.info("Angle", Value::Text(format!("{:.1}°", sweep.abs())));
        }
        self.info("Length", Value::Length(t.length().round() as Coord));
        self.flag("Locked", t.locked, on!(Track t.id, |o, v| o.locked = v)).tip(LOCKED_TIP);
    }

    fn via(&mut self, v: &Via) {
        let board = &self.scope.project.board;
        self.point("Position", v.pos, on!(Via v.id, |o, v| o.pos = v));
        // Each via keeps a ring of its own around the hole.
        self.length("Diameter", v.diameter, MIN_TEXT, on!(Via v.id, |o, v| o.diameter = v.max(o.drill + RING)));
        let min = board.rules.min_drill;
        self.length("Drill", v.drill, min, on!(Via v.id, |o, v| o.drill = v.min(o.diameter - RING)));
        // Blind and buried vias: only with inner layers.
        if self.scope.copper.len() > 2 {
            for (label, from) in [("From layer", true), ("To layer", false)] {
                let list = layers(&self.scope.copper);
                let set = on!(Via v.id, |o, l: LayerId| {
                    let other = if from { o.to } else { o.from };
                    if l != other {
                        (o.from, o.to) = if l.0 < other.0 { (l, other) } else { (other, l) };
                    }
                });
                self.choice(label, layer_key(if from { v.from } else { v.to }), list, set);
            }
            self.info("Kind", Value::Text(v.kind().to_string()));
        }
        self.flag("Locked", v.locked, on!(Via v.id, |o, v| o.locked = v)).tip(LOCKED_TIP);
    }

    fn zone(&mut self, z: &Zone) {
        let rules = &self.scope.project.board.rules;
        // What the net is called now: the zone follows a renamed net.
        let net = self.scope.doc.copper().zone_net(z).to_string();
        self.text("Net", &net, on!(Zone z.id, |o, v| o.net = v));
        self.copper_layer(z.layer, on!(Zone z.id, |o, v| o.layer = v));
        let whole = Editor::Number { max: 100.0, decimals: 0, speed: 1.0, suffix: "" };
        self.number(
            "Priority",
            z.priority as f64,
            whole,
            on!(Zone z.id, |o, v: f64| o.priority = v.round().max(0.0) as u32),
        );
        let set = on!(Zone z.id, |o, v| o.connection = v);
        self.choice("Pads", z.connection.label().into(), named(ZoneConnection::ALL, |c| c.label()), set);
        // Overrides of the design rules: the rule's value until edited.
        type Field = fn(&mut Zone) -> &mut Option<Coord>;
        let overrides: [(&'static str, Option<Coord>, Coord, Coord, Field); 4] = [
            ("Clearance", z.clearance, rules.clearance, 0, |z| &mut z.clearance),
            ("Min. width", z.min_width, rules.min_track_width, 0, |z| &mut z.min_width),
            ("Thermal gap", z.thermal_gap, rules.thermal_gap, 10_000, |z| &mut z.thermal_gap),
            ("Spoke width", z.thermal_spoke, rules.thermal_spoke, 10_000, |z| &mut z.thermal_spoke),
        ];
        for (label, value, rule, min, field) in overrides {
            self.rule(label, value, rule, min, on!(Zone z.id, |o, v| *field(o) = v));
        }
        let name = |i: &IslandRemoval| match i {
            IslandRemoval::Always => "Always",
            IslandRemoval::Never => "Never",
            IslandRemoval::BelowArea(_) => "Below an area",
        };
        let below = match z.islands {
            b @ IslandRemoval::BelowArea(_) => b,
            _ => IslandRemoval::BelowArea(ISLAND_AREA),
        };
        let all = named([IslandRemoval::Always, IslandRemoval::Never, below], name);
        self.choice("Remove islands", name(&z.islands).into(), all, on!(Zone z.id, |o, v| o.islands = v));
        if let IslandRemoval::BelowArea(area) = z.islands {
            let mm2 = Editor::Number { max: 1e6, decimals: 3, speed: 0.1, suffix: " mm²" };
            let set = on!(Zone z.id, |o, v: f64| o.islands = IslandRemoval::BelowArea((v * 1e12).round() as i64));
            self.number("Minimum area", area as f64 * 1e-12, mm2, set);
        }
        let fill = |manual: &bool| if *manual { "Manual" } else { "Automatic" };
        let set = on!(Zone z.id, |o, v| o.manual_fill = v);
        self.choice("Fill", fill(&z.manual_fill).into(), named([false, true], fill), set)
            .tip("Automatic: after every edit, unless that takes too long. Manual: only when asked to.");
        self.corners(&z.outline, &z.holes);
    }

    fn keepout(&mut self, k: &Keepout) {
        let all = k.layers.is_empty();
        self.flag_text(
            "Layers",
            "All copper layers",
            all,
            on!(Keepout k.id, |o, all| if all != o.layers.is_empty() {
                o.layers = if all { Vec::new() } else { vec![LayerId::TOP_COPPER] };
            }),
        );
        if !all {
            let scope = self.scope;
            for (layer, name) in &scope.copper {
                let layer = *layer;
                let set = on!(Keepout k.id, |o, on: bool| {
                    let mut layers = o.layers.clone();
                    layers.retain(|&l| l != layer);
                    if on {
                        layers.push(layer);
                        layers.sort();
                    }
                    // No layer left means all of them: keep at least one.
                    if !layers.is_empty() {
                        o.layers = layers;
                    }
                });
                self.flag_text("", name, k.layers.contains(&layer), set);
            }
        }
        type Field = fn(&mut Keepout) -> &mut bool;
        let flags: [(&'static str, bool, Field); 5] = [
            ("Tracks", k.no_tracks, |k| &mut k.no_tracks),
            ("Vias", k.no_vias, |k| &mut k.no_vias),
            ("Pads", k.no_pads, |k| &mut k.no_pads),
            ("Zone fills", k.no_pour, |k| &mut k.no_pour),
            ("Footprints", k.no_footprints, |k| &mut k.no_footprints),
        ];
        for (i, (text, value, field)) in flags.into_iter().enumerate() {
            let label = if i == 0 { "Keep out" } else { "" };
            self.flag_text(label, text, value, on!(Keepout k.id, |o, v| *field(o) = v));
        }
        self.corners(&k.outline, &k.holes);
    }

    fn corners(&mut self, outline: &[Point], holes: &[Vec<Point>]) {
        self.info("Corners", Value::Text(outline.len().to_string()));
        if !holes.is_empty() {
            self.info("Holes", Value::Text(holes.len().to_string()));
        }
    }
}

/// A reference or value text with its component's reference and value filled in.
fn shown_text(text: &Text, c: Option<&Component>) -> String {
    let (refdes, value) = c.map_or(("?", ""), |c| (&c.refdes, &c.value));
    fill_fields(&text.text, refdes, value)
}

fn resize(size: &mut Size, (w, h): (Option<Coord>, Option<Coord>)) {
    size.w = w.unwrap_or(size.w);
    size.h = h.unwrap_or(size.h);
}

/// Move the larger of a rectangle's coordinates `a` and `b` to make it `len` long.
fn stretch(a: &mut Coord, b: &mut Coord, len: Option<Coord>) {
    let Some(len) = len else { return };
    if *a > *b { *a = *b + len } else { *b = *a + len }
}

/// The same arc going counterclockwise.
fn counterclockwise(start: Angle, sweep: f64) -> (Angle, f64) {
    (if sweep < 0.0 { Angle::deg(start.degrees() + sweep) } else { start }, sweep.abs())
}
