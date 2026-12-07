//! Conversion of hand-made EasyEDA Pro documents (in EasyEDA's format; not EasyEDA's
//! library data).

use easyeda::{Fetched, footprint, import, symbol};
use model::*;

use easyeda::samples::{NOTICE, device, footprint_doc, symbol_doc};

fn mm(v: f64) -> Coord {
    (v * 1e6).round() as Coord
}

fn mil(v: f64) -> Coord {
    (v * 25_400.0).round() as Coord
}

#[test]
fn symbols_convert_with_units_pins_and_numbers() {
    let s = symbol::convert(&symbol_doc(), "C1", "DUAL").unwrap();
    assert_eq!(s.units.len(), 2);
    assert_eq!(s.unit_names, ["A", "B"]);
    assert_eq!((s.units[0].name.as_str(), s.units[1].name.as_str()), ("DUAL A", "DUAL B"));
    let u = &s.units[0];
    let pin = |n: &str| u.pins.iter().find(|p| p.name == n).unwrap_or_else(|| panic!("pin {n}"));
    // 10 mil units, moved 50 mil down so the pins are on the 100 mil grid.
    assert_eq!(pin("IN").pos, Point::new(mm(-5.08), mm(2.54)));
    assert_eq!(pin("IN").length, mm(2.54));
    assert_eq!(pin("IN").kind, PinKind::Input);
    assert_eq!(pin("OUT").kind, PinKind::Output);
    assert_eq!(pin("OUT").direction, Angle::deg(180.0));
    assert!(!pin("OUT").show_pad, "its number is hidden");
    assert_eq!(pin("GND").kind, PinKind::Passive);
    // GND twice on one spot: one pin with both numbers; NC twice: renamed by number.
    assert_eq!(u.pins.len(), 5);
    let gnd = pin("GND").id;
    let numbers: Vec<&str> = s.numbers.iter().filter(|n| n.1 == gnd).map(|n| n.2.as_str()).collect();
    assert_eq!(numbers, ["3", "4"]);
    assert!(u.pins.iter().any(|p| p.name == "NC_5") && u.pins.iter().any(|p| p.name == "NC_6"));
    for p in u.pins.iter() {
        assert_eq!((p.pos.x % mm(2.54), p.pos.y % mm(2.54)), (0, 0), "{} on the grid", p.name);
    }
    assert!(u.texts.iter().any(|t| t.text.text == "${REF}") && u.texts.iter().any(|t| t.text.text == "${VALUE}"));
    // Unit B: a nameless pin takes its number, the arc goes through its middle point.
    let b = &s.units[1];
    assert_eq!(b.pins.iter().next().unwrap().name, "7");
    assert!(!b.pins.iter().next().unwrap().show_name);
    assert!(b.shapes().any(|g| matches!(g, Shape::Polygon { .. })), "{:?}", b.graphics);
    let Some(Shape::Arc { center, radius, sweep, .. }) = b.shapes().find(|g| matches!(g, Shape::Arc { .. })) else {
        panic!("no arc: {:?}", b.graphics);
    };
    assert!((*center - Point::ZERO).length() < 3.0 && (radius - mm(2.54)).abs() < 3, "{center:?} {radius}");
    assert!((sweep + 90.0).abs() < 1e-3, "clockwise from the top to the right: {sweep}");
    assert_eq!(s.warnings, ["1 bezier shape(s) skipped"]);
    // The same document gives the same ids (re-imports update in place).
    assert_eq!(
        symbol::convert(&symbol_doc(), "C1", "DUAL").unwrap().units[0].pins.iter().next().unwrap().id,
        u.pins.iter().next().unwrap().id
    );
}

#[test]
fn footprints_convert_pads_layers_and_courtyard() {
    let f = footprint::convert(&footprint_doc(), "uuid-1", "TEST-FP").unwrap();
    let fp = &f.footprint;
    let pad = |n: &str| fp.pads.iter().find(|p| p.name == n).unwrap_or_else(|| panic!("pad {n}"));
    assert_eq!(pad("1").pos, Point::new(mil(-100.0), mil(50.0)));
    assert_eq!((pad("1").shape.clone(), pad("1").size), (PadShape::Rect, Size::new(mil(40.0), mil(20.0))));
    assert!(matches!(pad("1").kind, PadKind::Smd) && !pad("1").back);
    assert_eq!(pad("2").shape, PadShape::RoundRect { ratio: 0.25 });
    assert!(pad("2").back);
    assert_eq!(pad("2").rotation, Angle::deg(90.0));
    assert_eq!(pad("3").shape, PadShape::Circle);
    assert_eq!(pad("3").kind, PadKind::ThroughHole { drill: Size::new(mil(30.0), mil(30.0)) });
    // The slot is turned with its hole: along the oval's long side.
    assert_eq!(pad("4").shape, PadShape::Oval);
    assert_eq!(pad("4").kind, PadKind::ThroughHole { drill: Size::new(mil(30.0), mil(50.0)) });
    assert_eq!(pad("").kind, PadKind::NonPlatedHole { drill: Size::new(mil(40.0), mil(40.0)) });
    // A polygon pad, relative to its position; a hole of size 0 is none.
    let PadShape::Polygon { points } = &pad("6").shape else { panic!("{:?}", pad("6").shape) };
    assert!(points.contains(&Point::new(mil(-10.0), mil(-10.0))) && points.len() == 4, "{points:?}");
    assert!(matches!(pad("6").kind, PadKind::Smd));
    // Paste drawn over the exposed pad: it has none of its own.
    assert!(!pad("7").paste && pad("1").paste);
    let on = |l: FootprintLayer| fp.graphics.iter().filter(move |g| g.layer == l);
    assert_eq!(on(FootprintLayer::SolderPaste).count(), 1);
    // Silkscreen: a line, then an arc to (200, 50) sweeping 90° counterclockwise, so
    // about (200, 100).
    let silk: Vec<&Shape> = on(FootprintLayer::Silkscreen).map(|g| &g.shape).collect();
    assert!(matches!(silk[0], Shape::Line { width, .. } if *width == mil(10.0)), "{silk:?}");
    let Shape::Arc { center, radius, sweep, .. } = silk[1] else { panic!("{silk:?}") };
    let near = |a: Point, b: Point| (a - b).length() < 3.0;
    assert!(near(*center, Point::new(mil(200.0), mil(100.0))) && (radius - mil(50.0)).abs() < 3, "{center:?} {radius}");
    assert!((sweep - 90.0).abs() < 1e-3, "{sweep}");
    // The filled body is an outline on the fabrication layer; the 3D pin outline is left out.
    let fab: Vec<&Shape> = on(FootprintLayer::Fabrication).map(|g| &g.shape).collect();
    assert!(matches!(fab[..], [Shape::Polygon { fill: false, .. }]), "{fab:?}");
    // A courtyard around pads and body.
    let court: Vec<&Shape> = on(FootprintLayer::Courtyard).map(|g| &g.shape).collect();
    let Shape::Rect { a, b, .. } = court[0] else { panic!("{court:?}") };
    assert!(a.x < mil(-140.0) && b.x > mil(140.0) && a.y < mil(-150.0) && b.y > mil(160.0), "{a:?} {b:?}");
    assert!(fp.texts.iter().any(|t| t.text.text == "${REF}" && t.layer == FootprintLayer::Silkscreen));
    assert_eq!(f.warnings, ["1 shape(s) on EasyEDA layer 14 skipped", "1 string record(s) skipped"]);
}

#[test]
fn parts_connect_pads_to_pins_and_keep_their_source() {
    let item = Fetched {
        code: "C1".into(),
        device: device("C1"),
        symbol: Some(symbol_doc()),
        footprint: Some(footprint_doc()),
    };
    let out = import(std::slice::from_ref(&item));
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!((out.symbols.len(), out.footprints.len(), out.parts.len()), (2, 1, 1));
    let part = &out.parts[0];
    assert_eq!((part.name.as_str(), part.prefix.as_str(), part.default_value.as_str()), ("DUAL-1", "U", "DUAL-1"));
    assert_eq!(part.properties["LCSC"], "C1");
    assert_eq!(part.properties["MPN"], "DUAL-1");
    assert_eq!(part.properties["Manufacturer"], "ACME");
    assert_eq!(part.properties["JLCPCB part class"], "Extended Part");
    // Pads 1–7 by number: 1, 2, 3 (GND), 4 (GND, stacked), 6 (NC_6), 7 (unit B); not 5's
    // pad (none) nor the nameless hole.
    let v = &part.variants[0];
    assert_eq!(v.footprint, Some(out.footprints[0].id));
    assert_eq!(v.connections.len(), 6);
    assert!(out.warnings.iter().any(|w| w.contains("pad(s) of TEST-FP have no pin")), "{:?}", out.warnings);
    // Every object keeps the source and the notice, verbatim.
    let a = part.attribution.as_ref().unwrap();
    assert_eq!((a.source.as_str(), a.reference.as_str(), a.notice.as_str()), (easyeda::part::OFFICIAL, "C1", NOTICE));
    assert!(a.links.iter().any(|l| l == "https://easyeda.com") && a.links.iter().any(|l| l.contains("C1")));
    assert_eq!(out.footprints[0].attribution.as_ref().unwrap().reference, "TEST-FP");
    assert!(out.symbols.iter().all(|s| s.attribution.as_ref().is_some_and(|a| a.notice == NOTICE)));
    // Into a library, and again: updated in place.
    let mut lib = view::LibraryDoc::new(Library::new("LCSC"));
    let (added, _) = lib.upsert(out.symbols.clone(), out.footprints.clone(), out.parts.clone()).unwrap();
    assert_eq!(added, 4);
    assert!(lib.library().validate().is_empty(), "{:?}", lib.library().validate());
    let again = import(&[item]);
    assert_eq!(lib.upsert(again.symbols, again.footprints, again.parts).unwrap(), (0, 4));

    // Without a footprint: a "no footprint" variant; without a symbol: an error.
    let bare = Fetched { code: "C2".into(), device: device("C2"), symbol: Some(symbol_doc()), footprint: None };
    let none = Fetched { code: "C3".into(), device: device("C3"), symbol: None, footprint: None };
    let out = import(&[bare, none]);
    assert_eq!(out.parts.len(), 1);
    assert_eq!(out.parts[0].variants[0].footprint, None);
    assert_eq!(out.errors, ["C3: no symbol"]);
}

#[test]
fn encrypted_documents_decrypt() {
    use aes_gcm::aead::{Aead, KeyInit};
    use std::io::Write;
    let key = [7u8; 32];
    let iv = [9u8; 12];
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(footprint_doc().as_bytes()).unwrap();
    let plain = gz.finish().unwrap();
    let cipher = aes_gcm::Aes256Gcm::new_from_slice(&key).unwrap();
    let sealed = cipher.encrypt(&aes_gcm::Nonce::try_from(&iv[..]).unwrap(), &plain[..]).unwrap();
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    assert_eq!(easyeda::api::decrypt(&sealed, &hex(&key), &hex(&iv)).unwrap(), footprint_doc());
    assert!(easyeda::api::decrypt(&sealed, &hex(&[8u8; 32]), &hex(&iv)).is_err(), "wrong key");
}

#[test]
fn manufacturers_lose_their_chinese_name() {
    use easyeda::part::manufacturer;
    assert_eq!(manufacturer("TI(德州仪器)"), "TI");
    assert_eq!(manufacturer("HXY MOSFET(华轩阳电子)"), "HXY MOSFET");
    assert_eq!(manufacturer("Analog Devices (ADI)"), "Analog Devices (ADI)");
    assert_eq!(manufacturer("UNI-ROYAL(厚声)"), "UNI-ROYAL");
}
