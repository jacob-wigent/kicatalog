//! Behaviour checked against files written by KiCad itself.

use kicad_sexpr::Document;
use kicatalog_core::{UID_PROPERTY, symbol};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

fn read(name: &str) -> String {
    std::fs::read_to_string(format!("{DIR}/{name}")).unwrap()
}

/// Adding the id property must produce exactly what the KiCad 10 Symbol Editor writes when
/// it re-saves the file; otherwise every KiCad save reorders properties in every file.
#[test]
fn uid_property_lands_where_kicad_keeps_it() {
    let kicad = read("C_saved_by_kicad.kicad_sym");
    let uid = "e67c05f5-a67f-4c85-bf90-09e83ac8ed83";
    let mut doc = Document::parse(&read("C_stock.kicad_sym")).unwrap();
    symbol::set_property(symbol::single_mut(&mut doc).unwrap(), UID_PROPERTY, uid);
    assert_eq!(doc.write(), kicad);
}

#[test]
fn kicad_saved_file_round_trips() {
    let kicad = read("C_saved_by_kicad.kicad_sym");
    assert_eq!(Document::parse(&kicad).unwrap().write(), kicad);
}

/// Our footprint property (with its uuid) must be laid out and placed exactly as the KiCad
/// 10 Footprint Editor saves it: remove it from a KiCad-saved file and re-insert it.
#[test]
fn footprint_uid_property_matches_footprint_editor() {
    let kicad = read("R_0603_saved_by_kicad.kicad_mod");
    let mut doc = Document::parse(&kicad).unwrap();
    let pos = doc
        .root
        .items
        .iter()
        .position(|i| i.node.as_list().is_some_and(|l| l.value(1).as_deref() == Some(UID_PROPERTY)))
        .unwrap();
    doc.root.remove(pos);
    kicatalog_core::footprint::set_property_with_uuid(
        &mut doc,
        UID_PROPERTY,
        "52aa2f8f-4798-48f5-ab75-5f4a143f3157",
        "0bcb345b-0220-419e-8993-bc59424e658c",
    );
    assert_eq!(doc.write(), kicad);
}
