//! What a tool call is about, in a few words for people: the chat panel shows it next to
//! the tool's name. Reads the arguments leniently: an agent may still be writing them.

use serde_json::Value;

/// More names than this are counted instead.
const MAX_NAMES: usize = 6;
/// Longer names are cut.
const MAX_CHARS: usize = 60;

/// What the call of `tool` with these arguments is about ("R1" for get_component), if
/// they say anything worth showing.
pub fn summary(tool: &str, args: &Value) -> Option<String> {
    let text = |key: &str| args.get(key).and_then(name);
    let names = |key: &str| names(args.get(key));
    let flag = |key: &str| args.get(key).and_then(Value::as_bool) == Some(true);
    let count = |key: &str, one: &str| list(args.get(key)).map(|l| counted(l.len(), one));
    let file = |key: &str| {
        let path = args.get(key)?.as_str()?;
        name(&Value::from(path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next()?))
    };
    match tool {
        "get_component" => text("refdes"),
        "list_library_parts" => text("query"),
        "import_parts" | "update_parts" => count("parts", "part"),
        "search_kicad" => text("query").map(|q| if flag("footprints") { format!("{q} (footprints)") } else { q }),
        "search_lcsc" => text("query").map(|q| match args.get("page").and_then(Value::as_u64) {
            Some(page) if page > 1 => format!("{q} (page {page})"),
            _ => q,
        }),
        "import_kicad" => {
            let symbols = list(args.get("symbols")).into_iter().flatten().filter_map(|s| name(s.get("symbol")?));
            let footprints = list(args.get("footprints")).into_iter().flatten().filter_map(name);
            join(symbols.chain(footprints).collect())
        }
        "import_lcsc" => names("parts"),
        "list_objects" => text("kind").map(|k| words(&k)),
        "get_objects" => objects(args.get("ids")),
        "get_netlist" => names("nets").or_else(|| flag("problems_only").then(|| "problems".into())),
        "exclude_findings" => {
            count("keys", "finding").map(|n| if flag("include") { format!("include {n} again") } else { n })
        }
        "tidy_up" => objects(args.get("ids")).or_else(|| text("sheet")).or_else(|| text("view")),
        "measure_clearance" => {
            let kind = |key: &str| name(args.get(key)?.get("type")?).map(|k| words(&k));
            Some(format!("{} to {}", kind("a")?, kind("b")?))
        }
        "export_gerber" => text("assembly"),
        "execute" => commands(list(args.get("commands"))?),
        "get_selection" => text("sheet").or_else(|| text("view")),
        "set_selection" => match list(args.get("ids")) {
            Some([]) => Some("nothing".into()),
            _ => objects(args.get("ids")),
        },
        "screenshot" => {
            let part =
                names("parts").or_else(|| names("layers")).or_else(|| text("analysis")).or_else(|| text("sheet"));
            join([text("target"), part].into_iter().flatten().collect())
        }
        "simulate" => join([text("analysis"), names("signals")].into_iter().flatten().collect()),
        "get_spice_netlist" => text("analysis"),
        "create_library" => text("name"),
        "remove_library" | "save_library" => text("library").map(|l| file("library").unwrap_or(l)),
        "get_library_items" => names("items").or_else(|| text("library")),
        "edit_library" => {
            let changed = list(args.get("upsert")).into_iter().flatten().filter_map(|i| name(i.get("name")?));
            let deleted = list(args.get("delete")).into_iter().flatten().filter_map(name);
            let mut all: Vec<String> = Vec::new();
            // A part, its symbol and its footprint often share a name.
            for n in changed.chain(deleted.map(|n| format!("delete {n}"))) {
                if !all.contains(&n) {
                    all.push(n);
                }
            }
            join(all).or_else(|| text("library"))
        }
        "render_library_item" => text("item"),
        "open_library" | "import_kicad_project" | "save_project" => file("path"),
        "export_kicad_project" => file("dir"),
        _ => None,
    }
}

/// What `execute` runs: a single command with what it names, more of them counted by kind.
fn commands(commands: &[Value]) -> Option<String> {
    let kind = |c: &Value| name(c.get("command")?).map(|k| words(&k));
    if let [c] = commands {
        let subject = ["refdes", "name", "text", "net", "value"].iter().find_map(|k| name(c.get(k)?));
        let subject = subject.or_else(|| objects(c.get("ids")));
        return Some([kind(c)?, subject.unwrap_or_default()].join(" ").trim_end().to_string());
    }
    let kinds = tally(commands.iter().filter_map(kind));
    join(kinds.into_iter().map(|(k, n)| if n > 1 { format!("{k} ×{n}") } else { k }).collect())
}

/// Objects by their kind: "2 footprints, 1 track".
fn objects(ids: Option<&Value>) -> Option<String> {
    let kinds = tally(list(ids)?.iter().map(|id| id.get("type").and_then(name).map_or("object".into(), |k| words(&k))));
    join(kinds.into_iter().map(|(k, n)| counted(n, &k)).collect())
}

/// How often each comes up, in the order they first do.
fn tally(all: impl Iterator<Item = String>) -> Vec<(String, usize)> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for one in all {
        match counts.iter_mut().find(|(k, _)| *k == one) {
            Some((_, n)) => *n += 1,
            None => counts.push((one, 1)),
        }
    }
    counts
}

fn counted(n: usize, one: &str) -> String {
    match one.strip_suffix('y') {
        _ if n == 1 => format!("1 {one}"),
        Some(stem) => format!("{n} {stem}ies"),
        None if one.ends_with('s') => format!("{n} {one}es"),
        None => format!("{n} {one}s"),
    }
}

fn list(v: Option<&Value>) -> Option<&[Value]> {
    v?.as_array().map(Vec::as_slice)
}

fn names(v: Option<&Value>) -> Option<String> {
    join(list(v)?.iter().filter_map(name).collect())
}

fn join(mut names: Vec<String>) -> Option<String> {
    let more = names.len().saturating_sub(MAX_NAMES);
    names.truncate(MAX_NAMES);
    let more = if more > 0 { format!(" +{more}") } else { String::new() };
    (!names.is_empty()).then(|| names.join(", ") + &more)
}

/// A text on one line, not too long.
fn name(v: &Value) -> Option<String> {
    let line = v.as_str()?.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(MAX_CHARS) {
        _ if line.is_empty() => None,
        Some((end, _)) => Some(format!("{}…", &line[..end])),
        None => Some(line),
    }
}

fn words(name: &str) -> String {
    name.replace('_', " ")
}
