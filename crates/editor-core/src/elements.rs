//! Edits of the elements inside a library symbol or footprint (pins, pads, graphics,
//! texts): what [`Command::TransformElements`](crate::Command::TransformElements) and
//! [`Command::DeleteElements`](crate::Command::DeleteElements) do, also usable on a copy
//! (a paste moved into place before it is committed).

use model::*;

/// Move, turn or mirror `elems` of a symbol by `t`.
pub fn transform_symbol(sym: &mut Symbol, elems: &[Elem], t: &Transform) -> Result<(), String> {
    for &e in elems {
        match e {
            Elem::Pin(id) => {
                let pin = sym.pins.get_mut(id).ok_or("pin not found")?;
                pin.pos = t.point(pin.pos);
                pin.direction = t.angle(pin.direction);
            }
            Elem::Graphic(id) => {
                let g = sym.graphics.get_mut(id).ok_or("graphic not found")?;
                g.shape = g.shape.transformed(t);
            }
            Elem::Text(id) => {
                let tx = sym.texts.get_mut(id).ok_or("text not found")?;
                tx.text = tx.text.transformed(t);
            }
            Elem::Pad(_) => return Err("symbols have no pads".into()),
        }
    }
    Ok(())
}

/// Move, turn or mirror `elems` of a footprint by `t`. A mirrored pad turns the other way
/// round, and a polygon pad's outline is mirrored with it.
pub fn transform_footprint(fp: &mut Footprint, elems: &[Elem], t: &Transform) -> Result<(), String> {
    for &e in elems {
        match e {
            Elem::Pad(id) => {
                let pad = fp.pads.get_mut(id).ok_or("pad not found")?;
                pad.pos = t.point(pad.pos);
                let r = if t.mirror { Angle::deg(-pad.rotation.degrees()) } else { pad.rotation };
                pad.rotation = r.rotated_by(t.rotation);
                if t.mirror
                    && let PadShape::Polygon { points } = &mut pad.shape
                {
                    points.iter_mut().for_each(|p| p.x = -p.x);
                }
            }
            Elem::Graphic(id) => {
                let g = fp.graphics.get_mut(id).ok_or("graphic not found")?;
                g.shape = g.shape.transformed(t);
            }
            Elem::Text(id) => {
                let tx = fp.texts.get_mut(id).ok_or("text not found")?;
                tx.text = tx.text.transformed(t);
            }
            Elem::Pin(_) => return Err("footprints have no pins".into()),
        }
    }
    Ok(())
}

/// Remove `elems` from a symbol; those it doesn't have are skipped.
pub fn remove_from_symbol(sym: &mut Symbol, elems: &[Elem]) {
    for &e in elems {
        match e {
            Elem::Pin(id) => drop(sym.pins.remove(id)),
            Elem::Graphic(id) => drop(sym.graphics.remove(id)),
            Elem::Text(id) => drop(sym.texts.remove(id)),
            Elem::Pad(_) => {}
        }
    }
}

/// Remove `elems` from a footprint; those it doesn't have are skipped.
pub fn remove_from_footprint(fp: &mut Footprint, elems: &[Elem]) {
    for &e in elems {
        match e {
            Elem::Pad(id) => drop(fp.pads.remove(id)),
            Elem::Graphic(id) => drop(fp.graphics.remove(id)),
            Elem::Text(id) => drop(fp.texts.remove(id)),
            Elem::Pin(_) => {}
        }
    }
}
