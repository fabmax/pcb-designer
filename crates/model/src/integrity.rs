//! What every object of a project must satisfy: its references exist and its values make
//! sense. One rule set for all the ways an object gets into a project: the editing
//! commands check what they insert and replace, [`Project::validate`] checks every object
//! (imports, loaded files).

use std::fmt;

use crate::object::{Object, ObjectId};
use crate::project::Project;
use crate::schematic::PageSize;
use crate::{Id, LayerId, Point};

/// Why an object doesn't fit its project.
#[derive(Clone, Debug, PartialEq)]
pub enum Issue {
    /// It refers to an object the project doesn't have.
    Missing(ObjectId),
    Invalid(String),
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Issue::Missing(id) => write!(f, "references missing {id:?}"),
            Issue::Invalid(why) => f.write_str(why),
        }
    }
}

fn invalid<T>(why: impl Into<String>) -> Result<T, Issue> {
    Err(Issue::Invalid(why.into()))
}

impl Project {
    /// Whether `o` fits this project (as a new object or in place of the one with its
    /// id): the objects it refers to exist, and its values are usable. Rules about a
    /// change (what an object may not turn into) are the commands'.
    pub fn check_object(&self, o: &Object) -> Result<(), Issue> {
        let sch = &self.schematic;
        let board = &self.board;
        let sheet = |s: Id| if sch.sheets.contains(s) { Ok(()) } else { Err(Issue::Missing(ObjectId::Sheet(s))) };
        let layer = |l: LayerId| {
            if board.layers.iter().any(|b| b.id == l) {
                Ok(())
            } else {
                invalid(format!("no layer {l:?} on the board"))
            }
        };
        let copper = |l: LayerId| board.copper_layers().any(|c| c.id == l);
        let area = |outline: &[Point], holes: &[Vec<Point>]| {
            if outline.len() < 3 || holes.iter().any(|h| h.len() < 3) {
                return invalid("an outline needs three corners or more");
            }
            Ok(())
        };
        match o {
            Object::Sheet(s) => {
                if let Some(parent) = s.parent
                    && !sch.sheets.contains(parent)
                {
                    return Err(Issue::Missing(ObjectId::Sheet(parent)));
                }
                if s.parent.is_some() && (s.size.w <= 0 || s.size.h <= 0) {
                    return invalid("a sheet symbol needs a width and a height");
                }
                if let PageSize::Custom { w, h } = s.page.size
                    && (w <= 0 || h <= 0)
                {
                    return invalid("a custom page needs a positive width and height");
                }
                if s.title_block.is_some() && s.parent.is_some() {
                    return invalid("only the root sheet has a title block");
                }
                Ok(())
            }
            Object::Component(c) => match self.library.parts.get(c.part) {
                None => Err(Issue::Missing(ObjectId::LibPart(c.part))),
                Some(part) if part.variant(c.variant).is_none() => {
                    invalid("component variant does not belong to its part")
                }
                _ => Ok(()),
            },
            Object::Symbol(s) => {
                sheet(s.sheet)?;
                let Some(c) = sch.components.get(s.component) else {
                    return Err(Issue::Missing(ObjectId::Component(s.component)));
                };
                let units = self.library.parts.get(c.part).map_or(0, |part| part.units.len());
                if s.unit as usize >= units {
                    return invalid("symbol unit out of range");
                }
                Ok(())
            }
            Object::Wire(w) => sheet(w.sheet),
            Object::BusWire(w) => sheet(w.sheet),
            Object::BusEntry(e) => sheet(e.sheet),
            Object::Junction(j) => sheet(j.sheet),
            Object::NoConnect(n) => sheet(n.sheet),
            Object::PowerFlag(f) => sheet(f.sheet),
            Object::Label(l) => sheet(l.sheet),
            Object::SchText(t) => sheet(t.sheet),
            Object::SchGraphic(g) => sheet(g.sheet),
            Object::SymbolField(f) => {
                if sch.symbols.contains(f.symbol) {
                    Ok(())
                } else {
                    Err(Issue::Missing(ObjectId::Symbol(f.symbol)))
                }
            }
            Object::SchImage(i) => {
                sheet(i.sheet)?;
                self.check_placed_image(i.image, i.at.size)
            }
            Object::Footprint(f) => {
                if sch.components.contains(f.component) {
                    Ok(())
                } else {
                    Err(Issue::Missing(ObjectId::Component(f.component)))
                }
            }
            Object::FootprintField(f) => {
                if board.footprints.contains(f.footprint) {
                    Ok(())
                } else {
                    Err(Issue::Missing(ObjectId::Footprint(f.footprint)))
                }
            }
            Object::Track(t) => {
                if !t.layer.is_copper() || !copper(t.layer) {
                    return invalid("track must be on a copper layer of the board");
                }
                if t.width <= 0 {
                    return invalid("a track needs a width");
                }
                Ok(())
            }
            Object::Via(v) => {
                if !copper(v.from) || !copper(v.to) || v.from == v.to {
                    return invalid("a via spans two different copper layers of the board");
                }
                if v.drill <= 0 || v.drill >= v.diameter {
                    return invalid("via drill must be smaller than its diameter");
                }
                Ok(())
            }
            Object::Zone(z) => {
                if !copper(z.layer) {
                    return invalid("a zone must be on a copper layer of the board");
                }
                area(&z.outline, &z.holes)
            }
            Object::Keepout(k) => {
                k.layers.iter().try_for_each(|&l| layer(l))?;
                area(&k.outline, &k.holes)
            }
            Object::BoardGraphic(g) => layer(g.layer),
            Object::BoardText(t) => layer(t.layer),
            Object::BoardImage(i) => {
                layer(i.layer)?;
                self.check_placed_image(i.image, i.at.size)
            }
            Object::LibSymbol(_) | Object::LibFootprint(_) => Ok(()),
            Object::LibPart(part) => {
                for u in &part.units {
                    if !self.library.symbols.contains(u.symbol) {
                        return Err(Issue::Missing(ObjectId::LibSymbol(u.symbol)));
                    }
                }
                for f in part.variants.iter().filter_map(|v| v.footprint) {
                    if !self.library.footprints.contains(f) {
                        return Err(Issue::Missing(ObjectId::LibFootprint(f)));
                    }
                }
                Ok(())
            }
            Object::Image(f) => {
                let name = f.name.trim();
                if name.is_empty() || name != f.name || name.contains(['/', '\\']) || name == "." || name == ".." {
                    return invalid(format!("{:?} is no usable file name for an image", f.name));
                }
                if self.images.iter().any(|o| o.id != f.id && o.name.eq_ignore_ascii_case(&f.name)) {
                    return invalid(format!("another image is called {:?}", f.name));
                }
                Ok(())
            }
        }
    }

    fn check_placed_image(&self, image: Id, size: crate::Size) -> Result<(), Issue> {
        if !self.images.contains(image) {
            return Err(Issue::Missing(ObjectId::Image(image)));
        }
        if size.w <= 0 || size.h <= 0 {
            return invalid("an image needs a width and a height");
        }
        Ok(())
    }
}
