//! Editing texts in place: keys, the caret, and what a commit changes.

use editor_core::Command;
use model::builtin::{self, PART_RESISTOR};
use model::*;
use view::Document;
use view::text_edit::{EditKey, Mods, TextEdit, TextTarget};
use view::view::ViewId;

fn doc_with_text(text: &str) -> (Document, ViewId, Id) {
    let mut doc = Document::new(Project::new("T"));
    let sheet = doc.project().schematic.root_sheet().unwrap();
    let t = SchText { id: Id::new(), sheet, text: Text::new(text, Point::mm(10.0, 10.0), mm(1.27)) };
    let id = t.id;
    doc.execute(Command::Insert { objects: vec![Object::SchText(t)] }).unwrap();
    (doc, ViewId::Sheet(sheet), id)
}

const NONE: Mods = Mods { shift: false, word: false, line: false };
const SHIFT: Mods = Mods { shift: true, word: false, line: false };

fn edit(text: &str) -> TextEdit {
    TextEdit::new(TextTarget::SchText(Id::new()), text.into(), Text::new("", Point::ZERO, mm(1.0)))
}

#[test]
fn keys_move_the_caret_and_edit() {
    let mut e = edit("hello world");
    // Everything is selected at first: typing replaces it.
    e.insert("abc def");
    assert_eq!(e.text, "abc def");
    e.key(EditKey::Left, Mods { word: true, ..NONE });
    assert_eq!(e.cursor(), (4, 4));
    e.key(EditKey::Backspace, NONE);
    assert_eq!(e.text, "abcdef");
    e.key(EditKey::Home, NONE);
    e.key(EditKey::Right, SHIFT);
    e.key(EditKey::Right, SHIFT);
    assert_eq!(e.selected_text(), "ab");
    assert_eq!(e.cut().as_deref(), Some("ab"));
    assert_eq!(e.text, "cdef");
    e.key(EditKey::End, NONE);
    e.key(EditKey::Backspace, Mods { word: true, ..NONE });
    assert_eq!(e.text, "");
}

#[test]
fn multi_line_texts_take_shift_enter_and_move_between_lines() {
    let mut e = edit("");
    e.insert("ab");
    e.key(EditKey::Enter, SHIFT);
    e.insert("cdef");
    assert_eq!(e.text, "ab\ncdef");
    e.key(EditKey::Up, NONE);
    assert_eq!(e.cursor().0, 2, "end of the shorter line above");
    e.key(EditKey::Down, NONE);
    e.key(EditKey::Home, NONE);
    assert_eq!(e.cursor().0, 3);
    // Single-line texts: newlines become spaces, Shift+Enter commits.
    let mut l = TextEdit::new(TextTarget::Label(Id::new()), String::new(), Text::new("", Point::ZERO, mm(1.0)));
    l.insert("A\nB");
    assert_eq!(l.text, "A B");
    assert_eq!(l.key(EditKey::Enter, SHIFT), view::text_edit::Outcome::Commit);
}

#[test]
fn clicking_places_the_caret_by_the_drawn_glyphs() {
    let mut e = edit("abcd");
    let g = e.geometry();
    // Between the 2nd and 3rd character: half way along a left-aligned 4-char text.
    let mid = Point::new((g.frame[0].x + g.frame[1].x) / 2, g.text.pos.y + mm(0.5));
    e.click(mid, false);
    assert_eq!(e.cursor(), (2, 2));
    // Turned texts too.
    let mut turned = edit("abcd");
    turned.shape.rotation = Angle::DEG90;
    turned.click(Point::new(-mm(0.5), mm(0.1)), false);
    assert_eq!(turned.cursor().0, 0);
    turned.select_word(Point::new(-mm(0.5), mm(1.0)));
    assert_eq!(turned.selected_text(), "abcd");
}

#[test]
fn double_click_edits_a_text_and_commits_one_undo_step() {
    let (mut doc, view, id) = doc_with_text("old");
    assert!(doc.begin_text_edit(view, ObjectId::SchText(id), Point::ZERO));
    doc.with_text_edit(|e| e.insert("new\ntext"));
    doc.text_edit_key(EditKey::Enter, NONE).unwrap();
    assert!(doc.text_edit().is_none());
    assert_eq!(doc.project().schematic.texts.get(id).unwrap().text.text, "new\ntext");
    doc.undo();
    assert_eq!(doc.project().schematic.texts.get(id).unwrap().text.text, "old");
    // Esc leaves it as it was; an empty free text is deleted.
    doc.begin_text_edit(view, ObjectId::SchText(id), Point::ZERO);
    doc.with_text_edit(|e| e.insert("x"));
    doc.text_edit_key(EditKey::Escape, NONE).unwrap();
    assert_eq!(doc.project().schematic.texts.get(id).unwrap().text.text, "old");
    doc.begin_text_edit(view, ObjectId::SchText(id), Point::ZERO);
    doc.with_text_edit(|e| e.insert(""));
    doc.commit_text_edit().unwrap();
    assert!(doc.project().schematic.texts.is_empty());
}

#[test]
fn references_are_edited_at_their_symbol_text() {
    let mut doc = Document::new(Project::new("T"));
    doc.execute(Command::import_parts(&builtin::builtin_library(), &[PART_RESISTOR]).unwrap()).unwrap();
    let place = |doc: &mut Document, x: f64| {
        doc.execute(Command::PlacePart {
            part: PART_RESISTOR,
            variant: None,
            sheet: None,
            pos: Point::mm(x, 10.0),
            rotation: Angle::ZERO,
            mirror: false,
            refdes: None,
            value: None,
        })
        .unwrap();
    };
    place(&mut doc, 10.0);
    place(&mut doc, 30.0);
    let view = ViewId::Sheet(doc.project().schematic.root_sheet().unwrap());
    let s = &doc.project().schematic;
    let r2 = s.component_by_refdes("R2").unwrap().id;
    let sym = s.symbols_of(r2).next().unwrap().id;
    let field = |doc: &Document, t: &str| {
        doc.project().schematic.fields.iter().find(|f| f.symbol == sym && f.text.text == t).unwrap().id
    };
    let reference = field(&doc, "${REF}");
    assert!(doc.begin_text_edit(view, ObjectId::SymbolField(reference), Point::ZERO));
    assert_eq!(doc.text_edit().unwrap().1.text, "R2");
    // A used reference is refused and the old one stays.
    doc.with_text_edit(|e| e.insert("R1"));
    assert!(doc.commit_text_edit().unwrap_err().contains("already used"));
    assert!(doc.project().schematic.component_by_refdes("R2").is_some());
    doc.begin_text_edit(view, ObjectId::SymbolField(reference), Point::ZERO);
    doc.with_text_edit(|e| e.insert("R7"));
    doc.commit_text_edit().unwrap();
    assert_eq!(doc.project().schematic.components.get(r2).unwrap().refdes, "R7");
    // The value.
    doc.begin_text_edit(view, ObjectId::SymbolField(field(&doc, "${VALUE}")), Point::ZERO);
    doc.with_text_edit(|e| e.insert("4k7"));
    doc.commit_text_edit().unwrap();
    assert_eq!(doc.project().schematic.components.get(r2).unwrap().value, "4k7");
}

#[test]
fn library_texts_are_edited_in_their_item() {
    use view::item::Item;
    use view::text_edit::ItemTextEdit;
    let mut lib = view::LibraryDoc::new(Library::new("L"));
    let sym = lib.new_symbol("S").unwrap();
    let item = Item::Symbol(sym);
    let doc = &mut lib.doc;
    // What the item's editor tab keeps.
    let mut edit = ItemTextEdit::default();
    let first = doc.project().library.symbols.get(sym).unwrap().texts[0].id;
    assert!(edit.begin(doc, item, first, &Default::default()));
    assert_eq!(edit.get().map(|e| e.text.clone()).as_deref(), Some("${REF}"));
    // The editor draws it, and hides the text itself.
    assert!(edit.geometry().is_some());
    assert_eq!(edit.text(), Some(first));
    edit.with(|e| e.insert("Note"));
    edit.commit(doc).unwrap();
    assert!(edit.get().is_none());
    assert_eq!(doc.project().library.symbols.get(sym).unwrap().texts[0].text.text, "Note");
    // Emptied, it is removed (one undo step brings it back).
    assert!(edit.begin(doc, item, first, &Default::default()));
    edit.key(doc, EditKey::Backspace, NONE).unwrap();
    edit.key(doc, EditKey::Enter, NONE).unwrap();
    assert_eq!(doc.project().library.symbols.get(sym).unwrap().texts.len(), 1);
    doc.undo();
    assert_eq!(doc.project().library.symbols.get(sym).unwrap().texts[0].text.text, "Note");
    assert!(!edit.begin(doc, item, Id::new(), &Default::default()));
}

#[test]
fn text_tools_start_typing_where_clicked() {
    use view::pcb_tools::{PcbPlacer, PcbTool};
    use view::sch_tools::{SchPlacer, SchTool};
    let (mut doc, _, _) = doc_with_text("x");
    let before = doc.project().schematic.texts.len();
    let mut sch = SchPlacer::default();
    sch.set_tool(SchTool::Text);
    sch.rotate();
    sch.hover(&mut doc, Some(Point::mm(20.0, 20.0)));
    // The tool hands the text to the shell, which starts editing it in its views.
    let placed = sch.click(&mut doc, Point::mm(20.0, 20.0)).unwrap();
    assert!(placed.objects.is_empty());
    doc.begin_new_text(placed.text.unwrap());
    assert!(doc.text_edit().is_some_and(|(_, e)| e.text.is_empty()));
    doc.with_text_edit(|e| e.insert("Note"));
    doc.text_edit_key(EditKey::Enter, NONE).unwrap();
    let texts = &doc.project().schematic.texts;
    assert_eq!(texts.len(), before + 1);
    let t = &texts.iter().last().unwrap().text;
    assert_eq!((t.text.as_str(), t.pos, t.size, t.rotation), ("Note", Point::mm(20.0, 20.0), mm(1.27), Angle::DEG90));
    // Nothing typed: nothing added.
    let placed = sch.click(&mut doc, Point::mm(30.0, 20.0)).unwrap();
    doc.begin_new_text(placed.text.unwrap());
    doc.commit_text_edit().unwrap();
    assert_eq!(doc.project().schematic.texts.len(), before + 1);

    // On the board: Top Silkscreen, F puts it on the bottom.
    let mut pcb = PcbPlacer::default();
    pcb.set_tool(PcbTool::Text);
    pcb.flip();
    let p = Point::mm(5.0, 5.0);
    pcb.hover(&mut doc, Some((p, p)), mm(0.3));
    pcb.click(&mut doc).unwrap();
    doc.begin_new_text(pcb.take_new_text().unwrap());
    assert!(pcb.take_new_text().is_none());
    doc.with_text_edit(|e| e.insert("v1"));
    doc.commit_text_edit().unwrap();
    let b = doc.project().board.texts.iter().last().unwrap();
    assert_eq!((b.layer, b.text.text.as_str(), b.text.bold), (LayerId::BOTTOM_SILK, "v1", true));
}

#[test]
fn the_original_text_is_hidden_while_edited() {
    let count = |doc: &Document, v: ViewId| doc.view(v).scene.instance_count();
    let (mut doc, view, id) = doc_with_text("MMMMMMMMMMMM");
    let with = count(&doc, view);
    doc.execute(Command::Delete { ids: vec![ObjectId::SchText(id)] }).unwrap();
    let text = with - count(&doc, view);
    doc.undo();
    assert!(text > 20, "{text}");
    // The edit draws the text once (with its frame and caret), not over the original.
    assert!(doc.begin_text_edit(view, ObjectId::SchText(id), Point::ZERO));
    assert!(count(&doc, view) < with + text / 2, "{} vs {with} + {text}", count(&doc, view));
    doc.cancel_text_edit();
    assert_eq!(count(&doc, view), with);
    // Committed unchanged: drawn again too.
    doc.begin_text_edit(view, ObjectId::SchText(id), Point::ZERO);
    doc.commit_text_edit().unwrap();
    assert_eq!(count(&doc, view), with);
}

#[test]
fn library_editors_hide_the_original_text_too() {
    use view::item::{Elem, Item, ItemView};
    let mut lib = view::LibraryDoc::new(Library::new("L"));
    let sym = lib.new_symbol("S").unwrap();
    let mut v = ItemView::new();
    v.show(Some(Item::Symbol(sym)));
    v.sync(&lib.doc);
    let with = v.scene.instance_count();
    let first = lib.library().symbols.get(sym).unwrap().texts[0].id;
    v.hide_text_of(Some(Elem::Text(first)));
    assert!(v.scene.instance_count() < with);
    v.hide_text_of(None);
    assert_eq!(v.scene.instance_count(), with);
}

/// A text on a bottom layer reads from below: it is drawn, hit and edited mirrored about
/// its anchor, where its copper (zone cutouts, clearances) and the Gerber files put it.
#[test]
fn bottom_texts_are_mirrored_where_their_copper_is() {
    for (l, bottom) in [(LayerId::BOTTOM_SILK, true), (LayerId::TOP_SILK, false), (LayerId::inner(1), false)] {
        assert_eq!(l.is_bottom(), bottom, "{l:?}");
    }
    assert!(!LayerId::OUTLINE.is_bottom());
    let mut doc = Document::new(Project::new("T"));
    let at = Point::mm(50.0, 50.0);
    let text = |layer| BoardText { id: Id::new(), layer, text: Text::new("Hello", at, mm(2.0)) };
    let (top, bottom) = (text(LayerId::TOP_COPPER), text(LayerId::BOTTOM_COPPER));
    let (top_id, bottom_id) = (top.id, bottom.id);
    doc.execute(Command::Insert { objects: vec![Object::BoardText(top), Object::BoardText(bottom)] }).unwrap();
    let board = ViewId::Board;
    // Left-aligned: the top text runs right of its anchor, the bottom one left of it.
    let (right, left) = (at + Point::mm(3.0, 1.0), at + Point::mm(-3.0, 1.0));
    let hits = |p| doc.view(board).hits(doc.project(), p, mm(0.05));
    assert!(
        hits(right).contains(&ObjectId::BoardText(top_id)) && !hits(right).contains(&ObjectId::BoardText(bottom_id))
    );
    assert!(hits(left).contains(&ObjectId::BoardText(bottom_id)) && !hits(left).contains(&ObjectId::BoardText(top_id)));
    let copper = editor_core::copper::text_box(&doc.project().board.texts.get(bottom_id).unwrap().text, true).unwrap();
    assert!(copper.bounds().contains(left), "the copper box is where the text is drawn");

    // Edited in place mirrored too: a click at the left end is at the first character.
    assert!(doc.begin_text_edit(board, ObjectId::BoardText(bottom_id), left));
    let (_, e) = doc.text_edit().unwrap();
    assert!(e.mirror && e.geometry().mirror);
    doc.with_text_edit(|e| e.click(at + Point::mm(-0.1, 1.0), false));
    assert_eq!(doc.text_edit().unwrap().1.cursor().0, 0);
    doc.with_text_edit(|e| e.click(at + Point::mm(-9.0, 1.0), false));
    assert_eq!(doc.text_edit().unwrap().1.cursor().0, 5);
    assert!(doc.text_edit().unwrap().1.contains(left));
}
