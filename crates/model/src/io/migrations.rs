//! The migrations of [`super::MIGRATIONS`], on a file's JSON.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

/// Library 1 → 2: pins lose their numbers (a placed component shows the pads of its
/// variant instead), and their names become unique within the symbol.
///
/// - Pins of the same name on the same spot (KiCad's stacked pins) merge into the first:
///   the others' pad connections and simulation ports move to it.
/// - An empty or `~` name becomes the number; a repeated name gets the number appended
///   (`GND_10`), or a counter without one (`GND_2`).
/// - `show_number` becomes `show_pad`.
/// - An embedded part still equal to its library version (its stored content hash
///   matches) gets the hash of its migrated content: the library migrates the same way,
///   so "update from library" keeps calling it up to date.
pub(super) fn pins_without_numbers(v: &mut Value) -> Result<(), String> {
    let lib = v.as_object_mut().ok_or("not an object")?;
    let unchanged: Vec<bool> =
        parts(lib).iter().map(|p| stored_hash(p).is_some_and(|h| Some(h) == content_hash(lib, p).as_deref())).collect();

    // Merged pins: (symbol id, pin id) → the pin id that stays.
    let mut merged: HashMap<(String, String), String> = HashMap::new();
    if let Some(Value::Array(symbols)) = lib.get_mut("symbols") {
        for symbol in symbols {
            let sid = id_of(symbol).to_string();
            let Some(Value::Array(pins)) = symbol.get_mut("pins") else { continue };
            let mut first: HashMap<(String, String), String> = HashMap::new();
            pins.retain(|pin| {
                let key = (str_of(pin, "name").to_string(), pin.get("pos").map(Value::to_string).unwrap_or_default());
                match first.get(&key) {
                    Some(keep) => {
                        merged.insert((sid.clone(), id_of(pin).to_string()), keep.clone());
                        false
                    }
                    None => {
                        first.insert(key, id_of(pin).to_string());
                        true
                    }
                }
            });
            let mut used: HashSet<String> = HashSet::new();
            for (i, pin) in pins.iter_mut().enumerate() {
                let (name, number) = (str_of(pin, "name"), str_of(pin, "number"));
                let base = if name.is_empty() || name == "~" {
                    if number.is_empty() { (i + 1).to_string() } else { number.to_string() }
                } else if used.contains(name) && !number.is_empty() {
                    format!("{name}_{number}")
                } else {
                    name.to_string()
                };
                let mut unique = base.clone();
                let mut n = 2;
                while used.contains(&unique) {
                    unique = format!("{base}_{n}");
                    n += 1;
                }
                used.insert(unique.clone());
                let Value::Object(old) = std::mem::take(pin) else { return Err("a pin is no object".into()) };
                let mut new = Map::new();
                for (k, v) in old {
                    match k.as_str() {
                        "number" => {}
                        "name" => {
                            new.insert(k, Value::from(unique.clone()));
                        }
                        "show_number" => {
                            new.insert("show_pad".into(), v);
                        }
                        _ => {
                            new.insert(k, v);
                        }
                    }
                }
                *pin = Value::Object(new);
            }
        }
    }

    if !merged.is_empty()
        && let Some(Value::Array(parts)) = lib.get_mut("parts")
    {
        for part in parts {
            let units: Vec<String> = match part.get("units") {
                Some(Value::Array(u)) => u.iter().map(|u| str_of(u, "symbol").to_string()).collect(),
                _ => Vec::new(),
            };
            let remap = |c: &mut Value| {
                let unit = c.get("unit").and_then(Value::as_u64).unwrap_or(0) as usize;
                let Some(symbol) = units.get(unit) else { return };
                if let Some(keep) = merged.get(&(symbol.clone(), str_of(c, "pin").to_string())) {
                    c["pin"] = Value::from(keep.clone());
                }
            };
            if let Some(Value::Array(variants)) = part.get_mut("variants") {
                for v in variants {
                    if let Some(Value::Array(cs)) = v.get_mut("connections") {
                        cs.iter_mut().for_each(remap);
                    }
                }
            }
            if let Some(Value::Array(pins)) = part.get_mut("sim").and_then(|s| s.get_mut("pins")) {
                pins.iter_mut().for_each(remap);
            }
        }
    }

    let hashes: Vec<Option<String>> =
        parts(lib).iter().zip(&unchanged).map(|(p, &same)| if same { content_hash(lib, p) } else { None }).collect();
    if let Some(Value::Array(parts)) = lib.get_mut("parts") {
        for (part, hash) in parts.iter_mut().zip(hashes) {
            if let (Some(h), Some(source)) = (hash, part.get_mut("source")) {
                source["content_hash"] = Value::from(h);
            }
        }
    }
    Ok(())
}

/// Library 2 → 3: the graphics and texts of symbols and footprints get ids, derived from
/// their owner and place in the list ([`crate::library::element_id`]; importers and the
/// built-in library derive theirs the same way, so copies and libraries still agree). A
/// symbol's bare shapes and texts become `{id, shape}` and `{id, text}`. Content hashes
/// follow as in [`pins_without_numbers`].
pub(super) fn element_ids(v: &mut Value) -> Result<(), String> {
    let lib = v.as_object_mut().ok_or("not an object")?;
    let unchanged: Vec<bool> =
        parts(lib).iter().map(|p| stored_hash(p).is_some_and(|h| Some(h) == content_hash(lib, p).as_deref())).collect();
    for (list, wrap) in [("symbols", true), ("footprints", false)] {
        let Some(Value::Array(items)) = lib.get_mut(list) else { continue };
        for item in items {
            let owner: crate::Id = id_of(item).parse().map_err(|_| format!("{list}: an item without id"))?;
            for (field, kind, inner) in [("graphics", "graphic", "shape"), ("texts", "text", "text")] {
                let Some(Value::Array(elements)) = item.get_mut(field) else { continue };
                for (i, e) in elements.iter_mut().enumerate() {
                    // The id first, as the types write it.
                    let mut with_id = Map::new();
                    with_id.insert("id".into(), Value::from(crate::library::element_id(owner, kind, i).to_string()));
                    match (wrap, std::mem::take(e)) {
                        (true, old) => drop(with_id.insert(inner.into(), old)),
                        (false, Value::Object(old)) => with_id.extend(old),
                        (false, _) => return Err(format!("{list}: a {kind} is no object")),
                    }
                    *e = Value::Object(with_id);
                }
            }
        }
    }
    let hashes: Vec<Option<String>> =
        parts(lib).iter().zip(&unchanged).map(|(p, &same)| if same { content_hash(lib, p) } else { None }).collect();
    if let Some(Value::Array(parts)) = lib.get_mut("parts") {
        for (part, hash) in parts.iter_mut().zip(hashes) {
            if let (Some(h), Some(source)) = (hash, part.get_mut("source")) {
                source["content_hash"] = Value::from(h);
            }
        }
    }
    Ok(())
}

fn parts(lib: &Map<String, Value>) -> Vec<Value> {
    match lib.get("parts") {
        Some(Value::Array(p)) => p.clone(),
        _ => Vec::new(),
    }
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn id_of(v: &Value) -> &str {
    str_of(v, "id")
}

fn stored_hash(part: &Value) -> Option<&str> {
    part.get("source")?.get("content_hash")?.as_str()
}

/// [`crate::Library::content_hash`] on the file's JSON: the files keep the fields in the
/// order the types serialize them, so this hashes the same text.
fn content_hash(lib: &Map<String, Value>, part: &Value) -> Option<String> {
    let find = |list: &str, id: &str| match lib.get(list) {
        Some(Value::Array(items)) => items.iter().find(|i| id_of(i) == id).cloned(),
        _ => None,
    };
    let mut p = part.as_object()?.clone();
    p.remove("source");
    let mut symbols: Vec<Value> = Vec::new();
    for u in part.get("units")?.as_array()? {
        let id = str_of(u, "symbol");
        if !symbols.iter().any(|s| id_of(s) == id) {
            symbols.push(find("symbols", id)?);
        }
    }
    let mut footprints: Vec<Value> = Vec::new();
    for v in part.get("variants")?.as_array()? {
        let Some(id) = v.get("footprint").and_then(Value::as_str) else { continue };
        if !footprints.iter().any(|f| id_of(f) == id) {
            footprints.push(find("footprints", id)?);
        }
    }
    let tuple = Value::Array(vec![Value::Object(p), Value::Array(symbols), Value::Array(footprints)]);
    crate::Fnv1a::of_json(&tuple).ok()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::Library;

    #[test]
    fn pins_get_unique_names_and_stacked_pins_merge() {
        let pin = |id: &str, name: &str, number: &str, x: i64| {
            json!({ "id": id, "name": name, "number": number, "pos": [x, 0], "direction": 0, "length": 2540000,
                    "kind": "passive", "show_name": false, "show_number": true })
        };
        let id = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
        let mut v = json!({
            "id": id(99), "name": "L",
            "symbols": [{ "id": id(1), "name": "S", "pins": [
                pin(&id(11), "~", "1", 0),
                pin(&id(12), "", "2", 1),
                pin(&id(13), "GND", "5", 2),
                pin(&id(14), "GND", "6", 2),
                pin(&id(15), "GND", "10", 3),
                pin(&id(16), "1", "", 4),
            ] }],
            "footprints": [],
            "parts": [{ "id": id(2), "name": "P", "prefix": "U", "default_value": "", "units": [{ "name": "", "symbol": id(1) }],
                "variants": [{ "id": id(3), "name": "V", "connections": [{ "pad": id(21), "unit": 0, "pin": id(14) }] }] }]
        });
        pins_without_numbers(&mut v).unwrap();
        let lib: Library = serde_json::from_value(v).unwrap();
        let s = lib.symbols.iter().next().unwrap();
        let names: Vec<&str> = s.pins.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["1", "2", "GND", "GND_10", "1_2"]);
        assert!(s.pins.iter().all(|p| p.show_pad && !p.show_name));
        let c = &lib.parts.iter().next().unwrap().variants[0].connections[0];
        assert_eq!(c.pin.to_string(), id(13), "the stacked pin's pad moves to the first");
    }

    #[test]
    fn graphics_and_texts_get_ids() {
        let id = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
        let line = json!({ "type": "line", "a": [0, 0], "b": [1, 0], "width": 100 });
        let text = json!({ "text": "${REF}", "pos": [0, 0], "size": 1000 });
        let mut v = json!({
            "id": id(99), "name": "L",
            "symbols": [{ "id": id(1), "name": "S", "graphics": [line, line], "texts": [text], "pins": [] }],
            "footprints": [{ "id": id(2), "name": "F", "pads": [],
                "graphics": [{ "layer": "silkscreen", "shape": line }],
                "texts": [{ "layer": "silkscreen", "text": text }] }],
            "parts": [{ "id": id(3), "name": "P", "prefix": "U", "default_value": "",
                "units": [{ "name": "", "symbol": id(1) }],
                "variants": [{ "id": id(4), "name": "V", "footprint": id(2), "connections": [] }],
                "source": { "library": id(98), "library_name": "Lib", "part": id(3), "content_hash": "" } }]
        });
        // The copy is as its library has it.
        let before = content_hash(v.as_object().unwrap(), &v["parts"][0]).unwrap();
        v["parts"][0]["source"]["content_hash"] = Value::from(before.clone());
        element_ids(&mut v).unwrap();
        // Still up to date: the stored hash is the migrated content's (on the file's JSON,
        // as the migration computes it; `saved_files` checks real files against the types).
        let stored = stored_hash(&v["parts"][0]).unwrap().to_string();
        assert_ne!(stored, before);
        assert_eq!(content_hash(v.as_object().unwrap(), &v["parts"][0]), Some(stored));
        let lib: Library = serde_json::from_value(v).unwrap();
        let (s, f) = (lib.symbols.iter().next().unwrap(), lib.footprints.iter().next().unwrap());
        let ids: Vec<crate::Id> = s.graphics.ids().collect();
        assert_eq!(
            ids,
            [crate::library::element_id(s.id, "graphic", 0), crate::library::element_id(s.id, "graphic", 1)]
        );
        assert_eq!(s.texts[0].id, crate::library::element_id(s.id, "text", 0));
        assert_eq!(s.texts[0].text.text, "${REF}");
        assert_eq!(f.graphics[0].id, crate::library::element_id(f.id, "graphic", 0));
        assert_eq!(f.texts[0].id, crate::library::element_id(f.id, "text", 0));
    }
}
