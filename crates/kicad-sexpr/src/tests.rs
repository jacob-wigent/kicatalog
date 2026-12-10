use super::*;

const R_SYM: &str = include_str!("../tests/fixtures/R.kicad_sym");

fn kicad_property(name: &str, value: &str, hidden: bool) -> List {
    let mut p = List::new("property")
        .with_atom(Atom::string(name))
        .with_atom(Atom::string(value))
        .with_list(
            List::new("at").with_atom(Atom::number(0.0)).with_atom(Atom::number(0.0)).with_atom(Atom::number(0.0)),
        )
        .with_list(List::new("show_name").with_atom(Atom::symbol("no")))
        .with_list(List::new("do_not_autoplace").with_atom(Atom::symbol("no")));
    if hidden {
        p = p.with_list(List::new("hide").with_atom(Atom::symbol("yes")));
    }
    p.with_list(List::new("effects").with_list(
        List::new("font").with_list(List::new("size").with_atom(Atom::number(1.27)).with_atom(Atom::number(1.27))),
    ))
}

#[test]
fn unmodified_roundtrip_is_byte_identical() {
    let doc = Document::parse(R_SYM).unwrap();
    assert_eq!(doc.write(), R_SYM);
}

#[test]
fn crlf_and_odd_whitespace_survive() {
    let src = "  (a\r\n\t(b \"x y\"  c)\r\n  (d)\r\n)\r\n\r\n";
    let doc = Document::parse(src).unwrap();
    assert_eq!(doc.write(), src);
    assert_eq!(doc.newline(), "\r\n");
}

#[test]
fn fresh_property_matches_kicad_formatting() {
    let mut doc = Document::parse(R_SYM).unwrap();
    let sym = doc.root.find_mut("symbol").unwrap();
    let idx = sym
        .items
        .iter()
        .position(|i| {
            i.node
                .as_list()
                .is_some_and(|l| l.head() == Some("property") && l.value(1).as_deref() == Some("ki_keywords"))
        })
        .unwrap();
    sym.remove(idx);
    assert_ne!(doc.write(), R_SYM);
    let sym = doc.root.find_mut("symbol").unwrap();
    sym.insert_list(idx, kicad_property("ki_keywords", "R res resistor", true), Layout::Pretty);
    assert_eq!(doc.write(), R_SYM);
}

#[test]
fn edit_touches_only_the_edited_atom() {
    let mut doc = Document::parse(R_SYM).unwrap();
    let sym = doc.root.find_mut("symbol").unwrap();
    sym.find_keyed_mut("property", "Description").unwrap().set_atom(2, Atom::string("Resistor, \"edited\""));
    let out = doc.write();
    let changed: Vec<_> = R_SYM.lines().zip(out.lines()).filter(|(a, b)| a != b).collect();
    assert_eq!(
        changed,
        vec![(
            "\t\t(property \"Description\" \"Resistor\"",
            "\t\t(property \"Description\" \"Resistor, \\\"edited\\\"\""
        )]
    );
    let reparsed = Document::parse(&out).unwrap();
    let desc = reparsed
        .root
        .find("symbol")
        .unwrap()
        .find_keyed("property", "Description")
        .unwrap()
        .value(2)
        .unwrap()
        .into_owned();
    assert_eq!(desc, "Resistor, \"edited\"");
}

#[test]
fn inline_insert_into_lib_table() {
    let src = "(sym_lib_table\r\n\t(version 7)\r\n\t(lib (name \"A\") (type \"KiCad\") (uri \"x\") (options \"\") (descr \"\"))\r\n)\r\n";
    let mut doc = Document::parse(src).unwrap();
    let lib = List::new("lib")
        .with_list(List::new("name").with_atom(Atom::string("B")))
        .with_list(List::new("type").with_atom(Atom::string("KiCad")))
        .with_list(List::new("uri").with_atom(Atom::string("y")))
        .with_list(List::new("options").with_atom(Atom::string("")))
        .with_list(List::new("descr").with_atom(Atom::string("")))
        .with_list(List::new("hidden"));
    doc.root.push_list(lib, Layout::Inline);
    assert_eq!(
        doc.write(),
        "(sym_lib_table\r\n\t(version 7)\r\n\t(lib (name \"A\") (type \"KiCad\") (uri \"x\") (options \"\") (descr \"\"))\r\n\t(lib (name \"B\") (type \"KiCad\") (uri \"y\") (options \"\") (descr \"\") (hidden))\r\n)\r\n"
    );
}

#[test]
fn new_document_layout() {
    let doc = Document::new(
        List::new("kicad_symbol_lib")
            .with_list(List::new("version").with_atom(Atom::symbol("20251024")))
            .with_list(List::new("generator").with_atom(Atom::string("kicatalog"))),
    );
    assert_eq!(doc.write(), "(kicad_symbol_lib\n\t(version 20251024)\n\t(generator \"kicatalog\")\n)\n");
}

#[test]
fn string_escapes() {
    let a = Atom::string("a\"b\\c\nd");
    assert_eq!(a.raw(), r#""a\"b\\c\nd""#);
    assert_eq!(a.value(), "a\"b\\c\nd");
}

#[test]
fn numbers_like_kicad() {
    assert_eq!(Atom::number(1.27).raw(), "1.27");
    assert_eq!(Atom::number(0.0).raw(), "0");
    assert_eq!(Atom::number(-0.0).raw(), "0");
    assert_eq!(Atom::number(-2.54).raw(), "-2.54");
    assert_eq!(Atom::number(100.0).raw(), "100");
}

#[test]
fn parse_errors_have_positions() {
    let e = Document::parse("(a\n  (b \"x)\n").unwrap_err();
    assert_eq!((e.line, e.msg), (2, "unterminated string"));
    let e = Document::parse("(a (b)").unwrap_err();
    assert_eq!(e.msg, "unexpected end of file (unclosed list)");
    let e = Document::parse("(a) junk").unwrap_err();
    assert_eq!(e.msg, "unexpected content after the root list");
    assert!(Document::parse("junk").is_err());
}
