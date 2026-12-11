//! End-to-end tests of the file operations on a throwaway library repo, importing from a
//! fake "stock" folder built from real KiCad files (no KiCad installation needed).

use std::path::{Path, PathBuf};

use kicatalog_core::index::Index;
use kicatalog_core::ops::{self, Ctx, OpOutcome};
use kicatalog_core::stock::Stock;
use kicatalog_core::{Kind, LibraryRepo, Result, UID_PROPERTY, footprint, fsutil, git::Git, symbol};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../kicad-sexpr/tests/fixtures");

struct World {
    _tmp: tempfile::TempDir,
    repo: LibraryRepo,
    stock: Stock,
    index: Index,
    /// Real kicad-cli for tests that need KiCad; None keeps the other tests KiCad-free.
    cli: Option<PathBuf>,
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(Path::new(FIXTURES).join(name)).unwrap()
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A fake KiCad share dir: Device:R, a derived Device:R_Derived, Resistor_SMD:R_0603 + model.
fn make_stock(root: &Path) -> Stock {
    let r = fixture("R.kicad_sym");
    write(&root.join("symbols/Device.kicad_symdir/R.kicad_sym"), &r);
    let derived = "(kicad_symbol_lib\n\t(version 20251024)\n\t(generator \"kicad_symbol_editor\")\n\t(generator_version \"10.0\")\n\t(symbol \"R_Derived\"\n\t\t(extends \"R\")\n\t\t(property \"Reference\" \"R\"\n\t\t\t(at 0 0 0)\n\t\t\t(effects\n\t\t\t\t(font\n\t\t\t\t\t(size 1.27 1.27)\n\t\t\t\t)\n\t\t\t)\n\t\t)\n\t\t(embedded_fonts no)\n\t)\n)\n";
    write(&root.join("symbols/Device.kicad_symdir/R_Derived.kicad_sym"), derived);
    write(
        &root.join("footprints/Resistor_SMD.pretty/R_0603_1608Metric.kicad_mod"),
        &fixture("R_0603_1608Metric.kicad_mod"),
    );
    write(&root.join("3dmodels/Resistor_SMD.3dshapes/R_0603_1608Metric.step"), "ISO-10303-21; fake model");
    Stock {
        symbol_dir: Some(root.join("symbols")),
        footprint_dir: Some(root.join("footprints")),
        model_dir: Some(root.join("3dmodels")),
    }
}

impl World {
    fn new() -> World {
        let tmp = tempfile::tempdir().unwrap();
        let stock = make_stock(&tmp.path().join("stock"));
        let repo = LibraryRepo::init(tmp.path().join("lib")).unwrap();
        let index = Index::build(&repo, stock.model_dir.as_deref()).unwrap();
        World { _tmp: tmp, repo, stock, index, cli: None }
    }

    fn run(&mut self, f: impl FnOnce(&Ctx, &Stock) -> Result<OpOutcome>) -> OpOutcome {
        self.try_run(f).unwrap_or_else(|e| panic!("operation failed: {e}"))
    }

    fn try_run(&mut self, f: impl FnOnce(&Ctx, &Stock) -> Result<OpOutcome>) -> Result<OpOutcome> {
        let out = f(&Ctx { repo: &self.repo, index: &self.index, kicad_cli: self.cli.as_deref() }, &self.stock)?;
        self.index = Index::build(&self.repo, self.stock.model_dir.as_deref())?;
        Ok(out)
    }

    fn problems(&self, code: &str) -> usize {
        self.index.problems.iter().filter(|p| p.code == code).count()
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.repo.root().join(rel)
    }

    /// Standard setup: libraries "Passives" (symbols + footprints), stock items imported.
    fn with_imports() -> World {
        let mut w = World::new();
        w.run(|cx, _| ops::create_library(cx, Kind::Symbol, "Passives"));
        w.run(|cx, _| ops::create_library(cx, Kind::Footprint, "Passives"));
        w.run(|cx, s| ops::import_symbol(cx, s, "Device", "R_Derived", "Passives"));
        w.run(|cx, s| ops::import_footprint(cx, s, "Resistor_SMD", "R_0603_1608Metric", "Passives", true));
        w
    }
}

#[test]
fn create_library_registers_it_in_the_table() {
    let mut w = World::new();
    w.run(|cx, _| ops::create_library(cx, Kind::Symbol, "Passives"));
    let lib = w.index.library(Kind::Symbol, "Passives").unwrap();
    assert!(lib.in_table);
    let table = std::fs::read_to_string(w.path("sym-lib-table")).unwrap();
    assert!(table.contains(r#"(lib (name "Passives") (type "KiCad") (uri "${KICATALOG}/symbols/Passives.kicad_symdir") (options "") (descr ""))"#), "{table}");
    assert!(w.try_run(|cx, _| ops::create_library(cx, Kind::Symbol, "Passives")).is_err());
    assert!(w.try_run(|cx, _| ops::create_library(cx, Kind::Symbol, "Bad:Name")).is_err());
    assert!(w.index.problems.is_empty(), "{:?}", w.index.problems);
}

#[test]
fn import_derived_symbol_brings_parent_and_ids() {
    let w = World::with_imports();
    let child = w.index.symbol("Passives", "R_Derived").unwrap();
    let parent = w.index.symbol("Passives", "R").unwrap();
    assert_eq!(child.info.extends.as_deref(), Some("R"));
    assert_eq!(child.info.pin_count, 2, "pins are inherited from the parent");
    assert!(child.info.uid.is_some() && parent.info.uid.is_some());
    assert_ne!(child.info.uid, parent.info.uid);
    assert!(w.index.problems.is_empty(), "{:?}", w.index.problems);
}

#[test]
fn import_is_lossless_apart_from_the_id_property() {
    let w = World::with_imports();
    let stock = fixture("R.kicad_sym");
    let imported = std::fs::read_to_string(w.path("symbols/Passives.kicad_symdir/R.kicad_sym")).unwrap();
    let uid = w.index.symbol("Passives", "R").unwrap().info.uid.clone().unwrap();
    // Remove the inserted property block (11 lines in KiCad's layout) and compare.
    let lines: Vec<&str> = imported.split("\r\n").collect();
    let start = lines.iter().position(|l| l.contains(UID_PROPERTY)).unwrap();
    assert!(lines[start].ends_with(&format!("\"{uid}\"")));
    assert_eq!(lines[start + 10], "\t\t)");
    let without: Vec<&str> = lines[..start].iter().chain(lines[start + 11..].iter()).copied().collect();
    assert_eq!(without.join("\r\n"), stock);
}

#[test]
fn footprint_import_copies_models_into_the_repo() {
    let w = World::with_imports();
    let fp = w.index.footprint("Passives", "R_0603_1608Metric").unwrap();
    assert_eq!(fp.info.models, vec!["${KICATALOG}/models/Passives.3dshapes/R_0603_1608Metric.step"]);
    assert!(fp.model_status[0].exists && fp.model_status[0].in_repo);
    assert!(w.path("models/Passives.3dshapes/R_0603_1608Metric.step").is_file());
    assert!(fp.info.uid.is_some());
}

#[test]
fn footprint_import_without_models_is_flagged() {
    let mut w = World::new();
    w.run(|cx, _| ops::create_library(cx, Kind::Footprint, "Passives"));
    let out = w.run(|cx, s| ops::import_footprint(cx, s, "Resistor_SMD", "R_0603_1608Metric", "Passives", false));
    assert!(
        out.warnings.iter().any(|w| w.contains("3D models still point into the KiCad installation")),
        "{:?}",
        out.warnings
    );
    assert_eq!(w.problems("model_outside_repo"), 1);
    w.run(|cx, s| ops::bind_models(cx, s, Some(("Passives", "R_0603_1608Metric"))));
    assert_eq!(w.problems("model_outside_repo"), 0);
}

#[test]
fn rename_parent_updates_children() {
    let mut w = World::with_imports();
    let uid = w.index.symbol("Passives", "R").unwrap().info.uid.clone();
    w.run(|cx, _| ops::rename_item(cx, Kind::Symbol, "Passives", "R", "R_US"));
    let renamed = w.index.symbol("Passives", "R_US").unwrap();
    assert_eq!(renamed.info.uid, uid, "identity survives a rename");
    assert_eq!(renamed.info.unit_count, 1);
    assert_eq!(w.index.symbol("Passives", "R_Derived").unwrap().info.extends.as_deref(), Some("R_US"));
    let text = std::fs::read_to_string(w.path("symbols/Passives.kicad_symdir/R_US.kicad_sym")).unwrap();
    assert!(text.contains("(symbol \"R_US_0_1\"") && !text.contains("(symbol \"R_0_1\""));
    assert!(!w.path("symbols/Passives.kicad_symdir/R.kicad_sym").exists());
    assert!(w.index.problems.is_empty(), "{:?}", w.index.problems);
}

#[test]
fn parent_cannot_be_deleted_or_moved_while_children_exist() {
    let mut w = World::with_imports();
    w.run(|cx, _| ops::create_library(cx, Kind::Symbol, "Other"));
    assert!(w.try_run(|cx, _| ops::delete_item(cx, Kind::Symbol, "Passives", "R")).is_err());
    assert!(w.try_run(|cx, _| ops::move_item(cx, Kind::Symbol, "Passives", "R", "Other")).is_err());
    assert!(
        w.try_run(|cx, _| ops::move_item(cx, Kind::Symbol, "Passives", "R_Derived", "Other")).is_err(),
        "parent missing in Other"
    );
    w.run(|cx, _| ops::delete_item(cx, Kind::Symbol, "Passives", "R_Derived"));
    w.run(|cx, _| ops::move_item(cx, Kind::Symbol, "Passives", "R", "Other"));
    assert!(w.index.symbol("Other", "R").is_some());
}

#[test]
fn copy_assigns_new_identity_and_brings_parent() {
    let mut w = World::with_imports();
    w.run(|cx, _| ops::create_library(cx, Kind::Symbol, "Other"));
    w.run(|cx, _| ops::copy_item(cx, Kind::Symbol, "Passives", "R_Derived", "Other", Some("R_Copy")));
    let copy = w.index.symbol("Other", "R_Copy").unwrap();
    assert_eq!(copy.info.extends.as_deref(), Some("R"));
    assert!(w.index.symbol("Other", "R").is_some(), "parent copied along");
    assert_ne!(copy.info.uid, w.index.symbol("Passives", "R_Derived").unwrap().info.uid);
    assert!(w.index.problems.is_empty(), "{:?}", w.index.problems);
}

#[test]
fn footprint_rename_move_and_library_rename_retarget_symbols() {
    let mut w = World::with_imports();
    // Give the symbol a default footprint pointing at the imported one.
    let sym_path = w.path("symbols/Passives.kicad_symdir/R.kicad_sym");
    let mut doc = fsutil::read_doc(&sym_path).unwrap();
    symbol::set_property(symbol::single_mut(&mut doc).unwrap(), "Footprint", "Passives:R_0603_1608Metric");
    fsutil::write_doc(&sym_path, &doc).unwrap();
    w.index = Index::build(&w.repo, w.stock.model_dir.as_deref()).unwrap();

    // Models are bound to their footprint: they follow renames and moves.
    w.run(|cx, _| ops::rename_item(cx, Kind::Footprint, "Passives", "R_0603_1608Metric", "R_0603"));
    assert_eq!(w.index.symbol("Passives", "R").unwrap().info.footprint, "Passives:R_0603");
    assert!(w.path("models/Passives.3dshapes/R_0603.step").is_file());
    assert!(!w.path("models/Passives.3dshapes/R_0603_1608Metric.step").exists());

    w.run(|cx, _| ops::create_library(cx, Kind::Footprint, "Chip"));
    w.run(|cx, _| ops::move_item(cx, Kind::Footprint, "Passives", "R_0603", "Chip"));
    assert_eq!(w.index.symbol("Passives", "R").unwrap().info.footprint, "Chip:R_0603");
    assert!(w.path("models/Chip.3dshapes/R_0603.step").is_file());
    assert!(!w.path("models/Passives.3dshapes").exists(), "emptied model folder is removed");

    // Library rename moves the model folder of that library and rewrites model paths.
    w.run(|cx, _| ops::rename_library(cx, Kind::Footprint, "Chip", "SMD"));
    assert_eq!(w.index.symbol("Passives", "R").unwrap().info.footprint, "SMD:R_0603");
    let fp = w.index.footprint("SMD", "R_0603").unwrap();
    assert_eq!(fp.info.models, vec!["${KICATALOG}/models/SMD.3dshapes/R_0603.step"]);
    assert!(fp.model_status[0].exists, "{:?}", fp.model_status);
    assert!(w.index.problems.is_empty(), "{:?}", w.index.problems);
}

#[test]
fn models_are_copied_with_footprints_and_deleted_with_them() {
    let mut w = World::with_imports();
    w.run(|cx, _| ops::copy_item(cx, Kind::Footprint, "Passives", "R_0603_1608Metric", "Passives", Some("R_Copy")));
    assert_eq!(
        w.index.footprint("Passives", "R_Copy").unwrap().info.models,
        vec!["${KICATALOG}/models/Passives.3dshapes/R_Copy.step"]
    );
    assert!(w.path("models/Passives.3dshapes/R_0603_1608Metric.step").is_file(), "original keeps its model");
    w.run(|cx, _| ops::delete_item(cx, Kind::Footprint, "Passives", "R_Copy"));
    assert!(!w.path("models/Passives.3dshapes/R_Copy.step").exists());
    assert!(w.path("models/Passives.3dshapes/R_0603_1608Metric.step").is_file());
    assert!(w.index.problems.is_empty(), "{:?}", w.index.problems);
}

#[test]
fn unbound_and_orphan_models_are_reported_and_fixable() {
    let mut w = World::with_imports();
    // Rename the footprint behind KiCatalog's back (as KiCad's editor would), and drop a
    // stray model file into the models folder.
    let old = w.path("footprints/Passives.pretty/R_0603_1608Metric.kicad_mod");
    let mut doc = fsutil::read_doc(&old).unwrap();
    footprint::rename(&mut doc, "R_Small");
    fsutil::write_doc(&w.path("footprints/Passives.pretty/R_Small.kicad_mod"), &doc).unwrap();
    std::fs::remove_file(&old).unwrap();
    write(&w.path("models/Passives.3dshapes/Stray.step"), "stray");
    w.index = Index::build(&w.repo, w.stock.model_dir.as_deref()).unwrap();
    assert_eq!(w.problems("model_unbound"), 1);
    assert_eq!(w.problems("orphan_model"), 1);

    w.run(|cx, s| ops::bind_models(cx, s, None));
    assert_eq!(
        w.index.footprint("Passives", "R_Small").unwrap().info.models,
        vec!["${KICATALOG}/models/Passives.3dshapes/R_Small.step"]
    );
    assert!(!w.path("models/Passives.3dshapes/R_0603_1608Metric.step").exists());
    assert_eq!(w.problems("model_unbound"), 0);
    assert_eq!(w.problems("orphan_model"), 1, "unrelated files are reported, never deleted");
}

#[test]
fn symbol_names_never_contain_spaces() {
    let mut w = World::with_imports();
    w.run(|cx, _| ops::rename_item(cx, Kind::Symbol, "Passives", "R", "R Small US"));
    assert!(w.index.symbol("Passives", "R_Small_US").is_some());
    assert_eq!(w.index.symbol("Passives", "R_Derived").unwrap().info.extends.as_deref(), Some("R_Small_US"));
    w.run(|cx, _| ops::copy_item(cx, Kind::Symbol, "Passives", "R_Small_US", "Passives", Some(" R  Copy ")));
    assert!(w.index.symbol("Passives", "R__Copy").is_some());

    // A name with spaces created outside KiCatalog is reported and fixable.
    let src = w.path("symbols/Passives.kicad_symdir/R_Derived.kicad_sym");
    let mut doc = fsutil::read_doc(&src).unwrap();
    symbol::rename(symbol::single_mut(&mut doc).unwrap(), "R Derived");
    fsutil::write_doc(&w.path("symbols/Passives.kicad_symdir/R Derived.kicad_sym"), &doc).unwrap();
    std::fs::remove_file(&src).unwrap();
    w.index = Index::build(&w.repo, None).unwrap();
    assert_eq!(w.problems("symbol_name_spaces"), 1);
    w.run(|cx, _| ops::normalize_symbol_names(cx));
    assert!(w.index.symbol("Passives", "R_Derived").is_some());
    assert!(w.index.problems.is_empty(), "{:?}", w.index.problems);
}

#[test]
fn batch_import_shares_parents_and_skips_conflicts() {
    let mut w = World::new();
    w.run(|cx, _| ops::create_library(cx, Kind::Symbol, "Passives"));
    let items: Vec<ops::StockRef> = ["R_Derived", "R"]
        .iter()
        .map(|n| ops::StockRef { lib: "Device".into(), name: n.to_string() })
        .collect();
    // R_Derived brings R along, so the explicit R is a name clash and is skipped.
    let out = w.run(|cx, s| ops::import_batch(cx, s, Kind::Symbol, &items, "Passives", true));
    assert!(w.index.symbol("Passives", "R").is_some() && w.index.symbol("Passives", "R_Derived").is_some());
    assert!(out.warnings.iter().any(|m| m.starts_with("Skipped Device:R:")), "{:?}", out.warnings);
    // Nothing importable at all is an error.
    assert!(w.try_run(|cx, s| ops::import_batch(cx, s, Kind::Symbol, &items, "Passives", true)).is_err());

    w.run(|cx, _| ops::create_library(cx, Kind::Footprint, "Chip"));
    let fps = [ops::StockRef { lib: "Resistor_SMD".into(), name: "R_0603_1608Metric".into() }];
    let out = w.run(|cx, s| ops::import_batch(cx, s, Kind::Footprint, &fps, "Chip", true));
    assert_eq!(out.message, "Import footprint Resistor_SMD:R_0603_1608Metric into Chip");
    assert!(w.path("models/Chip.3dshapes/R_0603_1608Metric.step").is_file());
}

#[test]
fn duplicate_and_missing_ids_are_reported_and_fixable() {
    let mut w = World::with_imports();
    let src = w.path("symbols/Passives.kicad_symdir/R.kicad_sym");
    let mut doc = fsutil::read_doc(&src).unwrap();
    symbol::rename(symbol::single_mut(&mut doc).unwrap(), "R_Dup");
    fsutil::write_doc(&w.path("symbols/Passives.kicad_symdir/R_Dup.kicad_sym"), &doc).unwrap();
    let fp_path = w.path("footprints/Passives.pretty/R_0603_1608Metric.kicad_mod");
    let mut fp = fsutil::read_doc(&fp_path).unwrap();
    let uid_pos = fp
        .root
        .items
        .iter()
        .position(|i| i.node.as_list().is_some_and(|l| l.value(1).as_deref() == Some(UID_PROPERTY)))
        .unwrap();
    fp.root.remove(uid_pos);
    fsutil::write_doc(&fp_path, &fp).unwrap();
    w.index = Index::build(&w.repo, w.stock.model_dir.as_deref()).unwrap();
    assert_eq!(w.problems("duplicate_uid"), 2);
    assert_eq!(w.problems("missing_uid"), 1);
    w.run(|cx, _| ops::regenerate_uid(cx, Kind::Symbol, "Passives", "R_Dup"));
    w.run(|cx, _| ops::assign_uids(cx, None));
    assert!(w.index.problems.is_empty(), "{:?}", w.index.problems);
    assert!(footprint::get_property(&fsutil::read_doc(&fp_path).unwrap(), UID_PROPERTY).is_some());
}

#[test]
fn tables_sync_and_single_file_conversion() {
    let mut w = World::new();
    // A single-file library dropped in by hand, not registered anywhere.
    let mut single = fixture("R.kicad_sym");
    single = single.replacen("\t(symbol \"R\"", "\t(symbol \"R2\"\r\n\t\t(in_bom yes)\r\n\t)\r\n\t(symbol \"R\"", 1);
    write(&w.path("symbols/Legacy.kicad_sym"), &single);
    std::fs::create_dir_all(w.path("footprints/Loose.pretty")).unwrap();
    w.index = Index::build(&w.repo, None).unwrap();
    assert_eq!(w.problems("not_in_table"), 2);
    assert_eq!(w.problems("single_file_library"), 1);
    w.run(|cx, _| ops::sync_tables(cx));
    assert_eq!(w.problems("not_in_table"), 0);
    w.run(|cx, _| ops::convert_to_symdir(cx, "Legacy"));
    assert!(w.path("symbols/Legacy.kicad_symdir/R.kicad_sym").is_file());
    assert!(w.path("symbols/Legacy.kicad_symdir/R2.kicad_sym").is_file());
    assert!(!w.path("symbols/Legacy.kicad_sym").exists());
    // The converted R file is the stock symdir file byte for byte.
    assert_eq!(
        std::fs::read_to_string(w.path("symbols/Legacy.kicad_symdir/R.kicad_sym")).unwrap(),
        fixture("R.kicad_sym")
    );
    assert_eq!(w.problems("missing_uid"), 2);
    assert_eq!(w.index.problems.iter().filter(|p| p.code != "missing_uid").count(), 0, "{:?}", w.index.problems);
    // Library tables: removing a folder by hand leaves an orphan entry that sync removes.
    std::fs::remove_dir(w.path("footprints/Loose.pretty")).unwrap();
    w.index = Index::build(&w.repo, None).unwrap();
    assert_eq!(w.problems("table_orphan"), 1);
    w.run(|cx, _| ops::sync_tables(cx));
    assert_eq!(w.problems("table_orphan"), 0);
}

#[test]
fn empty_library_delete_only() {
    let mut w = World::with_imports();
    assert!(w.try_run(|cx, _| ops::delete_library(cx, Kind::Symbol, "Passives")).is_err());
    w.run(|cx, _| ops::create_library(cx, Kind::Symbol, "Empty"));
    w.run(|cx, _| ops::delete_library(cx, Kind::Symbol, "Empty"));
    assert!(w.index.library(Kind::Symbol, "Empty").is_none());
    assert!(!std::fs::read_to_string(w.path("sym-lib-table")).unwrap().contains("Empty"));
}

fn git_available() -> bool {
    std::process::Command::new("git").arg("--version").output().is_ok()
}

#[test]
fn git_commits_operations_without_outside_changes() {
    if !git_available() {
        return;
    }
    let mut w = World::new();
    let git = Git::new(w.repo.root());
    git.init().unwrap();
    for (k, v) in [("user.name", "KiCatalog Test"), ("user.email", "test@example.invalid")] {
        std::process::Command::new("git").arg("-C").arg(w.repo.root()).args(["config", k, v]).output().unwrap();
    }
    let paths: Vec<PathBuf> = kicatalog_core::git::LIBRARY_PATHS.iter().map(|p| w.repo.root().join(p)).collect();
    assert!(git.commit_paths(&paths, "Initial library").unwrap().is_some());
    let out = w.run(|cx, _| ops::create_library(cx, Kind::Symbol, "Passives"));
    git.ensure_editable().unwrap();
    assert!(git.commit_paths(&out.touched, &out.message).unwrap().is_some());
    assert_eq!(git.status().unwrap().dirty, 0);

    // Changes made "in KiCad": a new symbol, and an edit to one that will be renamed.
    let lib_dir = "symbols/Passives.kicad_symdir";
    write(&w.path(&format!("{lib_dir}/R.kicad_sym")), &fixture("R.kicad_sym"));
    let out = w.run(|cx, _| ops::create_library(cx, Kind::Footprint, "Chip"));
    git.commit_paths(&[w.path(&format!("{lib_dir}/R.kicad_sym"))], "Add R").unwrap();
    git.commit_paths(&out.touched, &out.message).unwrap();
    write(&w.path(&format!("{lib_dir}/Drawn.kicad_sym")), &fixture("R.kicad_sym").replace("\"R\"", "\"Drawn\""));
    let edited = fixture("R.kicad_sym").replace("Resistor", "Resistor (edited in KiCad)");
    write(&w.path(&format!("{lib_dir}/R.kicad_sym")), &edited);
    write(&w.path("notes.txt"), "not library content");

    // An operation on an untouched file leaves the outside changes uncommitted.
    let before = git.outside_changes().unwrap();
    assert_eq!(before.len(), 2, "{before:?}");
    let out = w.run(|cx, _| ops::create_library(cx, Kind::Footprint, "Other"));
    let c = git.commit_operation(&out.touched, &out.message, &before).unwrap();
    assert!(c.commit.is_some() && c.recorded.is_none());
    assert_eq!(git.status().unwrap().dirty, 3, "Drawn, R and notes.txt stay uncommitted");

    // Renaming the edited symbol must commit its outside edit first, separately.
    let before = git.outside_changes().unwrap();
    let out = w.run(|cx, _| ops::rename_item(cx, Kind::Symbol, "Passives", "R", "R_US"));
    let c = git.commit_operation(&out.touched, &out.message, &before).unwrap();
    assert_eq!(c.recorded.as_ref().unwrap().1, vec![format!("{lib_dir}/R.kicad_sym")]);
    let git_out = |args: &[&str]| {
        let o = std::process::Command::new("git").arg("-C").arg(w.repo.root()).args(args).output().unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    assert_eq!(
        git_out(&["log", "--format=%s"]).lines().collect::<Vec<_>>(),
        [
            "Rename symbol Passives:R to Passives:R_US",
            "Record outside changes to R.kicad_sym",
            "Create footprint library Other",
            "Create footprint library Chip",
            "Add R",
            "Create symbol library Passives",
            "Initial library"
        ]
    );
    // The recorded commit holds the KiCad edit exactly; the rename commit only the rename.
    assert!(git_out(&["show", "HEAD~1:symbols/Passives.kicad_symdir/R.kicad_sym"]).contains("edited in KiCad"));
    let rename_diff = git_out(&["diff", "-M", "HEAD~1", "HEAD"]);
    assert!(rename_diff.contains("rename to symbols/Passives.kicad_symdir/R_US.kicad_sym"), "{rename_diff}");
    assert!(!rename_diff.contains("edited in KiCad"), "{rename_diff}");
    let st = git.status().unwrap();
    assert_eq!(st.dirty, 2, "Drawn and notes.txt are still uncommitted");
}

/// With a real kicad-cli, imported footprints are normalised so that re-saving them in
/// KiCad (equivalent to `kicad-cli fp upgrade --force`, verified against a Footprint
/// Editor save) changes nothing at all.
#[test]
fn imported_footprint_is_stable_under_kicad_resave() {
    let Some(cli) = kicatalog_core::KicadInstall::detect(&Default::default()).kicad_cli else {
        eprintln!("kicad-cli not found; skipping");
        return;
    };
    let mut w = World::new();
    w.cli = Some(cli.clone());
    w.run(|cx, _| ops::create_library(cx, Kind::Footprint, "Passives"));
    let out = w.run(|cx, s| ops::import_footprint(cx, s, "Resistor_SMD", "R_0603_1608Metric", "Passives", true));
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let path = w.path("footprints/Passives.pretty/R_0603_1608Metric.kicad_mod");
    let imported = std::fs::read_to_string(&path).unwrap();
    assert!(imported.contains("(generator \"pcbnew\")"), "normalised by kicad-cli");
    let resaved = kicatalog_core::kicad::normalize_footprint(&cli, "R_0603_1608Metric", &imported).unwrap();
    assert_eq!(resaved, imported);
    let fp = w.index.footprint("Passives", "R_0603_1608Metric").unwrap();
    assert!(fp.info.uid.is_some() && fp.model_status[0].in_repo);
}

// ---------------------------------------------------------------- parts (Milestone 2)

use kicatalog_core::kicad_http;
use kicatalog_core::parts::PartInput;

fn resistor_input(w: &World, mpn: &str, resistance: &str) -> PartInput {
    let sym = w.index.symbol("Passives", "R").unwrap().info.uid.clone();
    let fp = w.index.footprint("Passives", "R_0603_1608Metric").unwrap().info.uid.clone();
    let mut params = std::collections::BTreeMap::new();
    for (k, v) in
        [("package", "0603"), ("mounting", "SMD"), ("resistance", resistance), ("tolerance", "1%"), ("power", "0.1W")]
    {
        params.insert(k.to_string(), v.to_string());
    }
    PartInput {
        part_type: "resistor".into(),
        mpn: mpn.into(),
        manufacturer: "Yageo".into(),
        datasheet: "https://example.com/rc.pdf".into(),
        symbol: sym,
        footprint: fp,
        params,
        ..Default::default()
    }
}

#[test]
fn registry_is_seeded_by_init() {
    let w = World::new();
    assert!(w.path("registry/parameters.toml").is_file());
    assert!(!w.path("registry/.gitkeep").exists());
    assert!(!w.index.registry.using_defaults);
    assert!(w.index.problems.is_empty(), "{:?}", w.index.problems);
}

#[test]
fn create_part_and_serve_it_to_kicad() {
    let mut w = World::with_imports();
    let input = resistor_input(&w, "RC0603FR-0710KL", "10k");
    let out = w.run(|cx, _| ops::save_part(cx, &input));
    assert_eq!(out.message, "Create part RC0603FR-0710KL");
    let text = std::fs::read_to_string(w.path("parts/resistor/RC0603FR-0710KL.toml")).unwrap();
    assert!(text.contains("resistance = 10000.0 # 10kΩ"), "{text}");
    assert!(text.contains("mounting = \"smd\""), "enum normalised: {text}");
    assert!(text.contains("# Passives:R\n"), "{text}");

    let entry = w.index.part_by_mpn("RC0603FR-0710KL").unwrap();
    assert!(entry.issues.is_empty(), "{:?}", entry.issues);
    assert_eq!(entry.symbol_ref.as_deref(), Some("Passives:R"));
    assert_eq!(w.index.symbol("Passives", "R").unwrap().used_by, 1);
    assert_eq!(w.index.footprint("Passives", "R_0603_1608Metric").unwrap().used_by, 1);
    assert_eq!(w.index.symbol("Passives", "R_Derived").unwrap().used_by, 0);

    let cats = kicad_http::categories(&w.index);
    assert_eq!(cats.as_array().unwrap().len(), 5, "every type is listed, even empty ones");
    let list = kicad_http::category_parts(&w.index, "resistor");
    let rec = &list[0];
    assert_eq!(rec["name"], "RC0603FR-0710KL");
    assert_eq!(rec["symbolIdStr"], "Passives:R");
    assert_eq!(rec["description"], "RES 10kΩ 1% 100mW 0603");
    assert_eq!(rec["exclude_from_bom"], "False");
    let f = &rec["fields"];
    assert_eq!(f["reference"]["value"], "R");
    assert_eq!(f["value"]["value"], "10k");
    assert_eq!(f["value"]["visible"], "True");
    assert_eq!(f["footprint"]["value"], "Passives:R_0603_1608Metric");
    assert_eq!(f["footprint"]["visible"], "False");
    assert_eq!(f["MPN"]["value"], "RC0603FR-0710KL");
    assert_eq!(f["Manufacturer"]["value"], "Yageo");
    assert_eq!(f["Tolerance"]["value"], "1%");
    assert_eq!(f["Power"]["value"], "100mW");
    assert_eq!(f["Resistance"]["value"], "10kΩ", "unlisted params export under their label");
    assert_eq!(f["KiCatalog_Part"]["value"], entry.part.id.as_str());
    assert!(rec["keywords"].as_str().unwrap().contains("Yageo"));
    assert_eq!(kicad_http::category_parts(&w.index, "nonexistent"), serde_json::json!([]));
}

#[test]
fn invalid_parts_are_refused() {
    let mut w = World::with_imports();
    let mut input = resistor_input(&w, "X1", "10k");
    input.params.remove("tolerance");
    let err = w.try_run(|cx, _| ops::save_part(cx, &input)).unwrap_err().to_string();
    assert!(err.contains("params.tolerance: Tolerance is required"), "{err}");
    let mut input = resistor_input(&w, "X1", "ten k");
    input.symbol = Some("no-such-uid".into());
    let err = w.try_run(|cx, _| ops::save_part(cx, &input)).unwrap_err().to_string();
    assert!(
        err.contains("params.resistance") && err.contains("symbol: symbol no-such-uid is not in the library"),
        "{err}"
    );
    let ok = resistor_input(&w, "X1", "10k");
    w.run(|cx, _| ops::save_part(cx, &ok));
    let dup = resistor_input(&w, "x1", "22k");
    let err = w.try_run(|cx, _| ops::save_part(cx, &dup)).unwrap_err().to_string();
    assert!(err.contains("another part already uses this MPN"), "{err}");
}

#[test]
fn rename_part_moves_file_and_warns() {
    let mut w = World::with_imports();
    let input = resistor_input(&w, "OLD-1", "10k");
    w.run(|cx, _| ops::save_part(cx, &input));
    let id = w.index.part_by_mpn("OLD-1").unwrap().part.id.clone();
    let mut renamed = resistor_input(&w, "NEW-1", "10k");
    renamed.id = Some(id.clone());
    let out = w.run(|cx, _| ops::save_part(cx, &renamed));
    assert_eq!(out.message, "Rename part OLD-1 to NEW-1");
    assert!(out.warnings.iter().any(|m| m.contains("relinked")));
    assert!(!w.path("parts/resistor/OLD-1.toml").exists());
    assert_eq!(w.index.part(&id).unwrap().part.mpn, "NEW-1");
    // Case-only rename works on case-insensitive file systems too.
    let mut cased = resistor_input(&w, "new-1", "10k");
    cased.id = Some(id.clone());
    w.run(|cx, _| ops::save_part(cx, &cased));
    assert_eq!(w.index.parts.len(), 1);
    assert_eq!(w.index.part(&id).unwrap().part.mpn, "new-1");
}

#[test]
fn atomics_used_by_parts_are_protected_but_can_be_renamed() {
    let mut w = World::with_imports();
    let input = resistor_input(&w, "RC1", "10k");
    w.run(|cx, _| ops::save_part(cx, &input));
    w.run(|cx, _| ops::delete_item(cx, Kind::Symbol, "Passives", "R_Derived"));
    let err = w.try_run(|cx, _| ops::delete_item(cx, Kind::Symbol, "Passives", "R")).unwrap_err().to_string();
    assert!(err.contains("1 part(s) use Passives:R (RC1)"), "{err}");
    let err = w.try_run(|cx, _| ops::delete_item(cx, Kind::Footprint, "Passives", "R_0603_1608Metric")).unwrap_err();
    assert!(err.to_string().contains("RC1"));
    // Rename the symbol: the part follows it through the id.
    w.run(|cx, _| ops::rename_item(cx, Kind::Symbol, "Passives", "R", "R_US"));
    let entry = w.index.part_by_mpn("RC1").unwrap();
    assert_eq!(entry.symbol_ref.as_deref(), Some("Passives:R_US"));
    assert_eq!(kicad_http::category_parts(&w.index, "resistor")[0]["symbolIdStr"], "Passives:R_US");
}

#[test]
fn hand_edited_part_files_are_checked() {
    let mut w = World::with_imports();
    let input = resistor_input(&w, "RC2", "10k");
    w.run(|cx, _| ops::save_part(cx, &input));
    let path = w.path("parts/resistor/RC2.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let text = text.replace("resistance = 10000.0 # 10kΩ", "resistance = \"10k\"\n\"Resistance (Ohms)\" = 5");
    std::fs::write(&path, text).unwrap();
    w.index = Index::build(&w.repo, w.stock.model_dir.as_deref()).unwrap();
    let entry = w.index.part_by_mpn("RC2").unwrap();
    let msgs: Vec<&str> = entry.issues.iter().map(|i| i.message.as_str()).collect();
    assert!(msgs.iter().any(|m| m.contains("stored as text \"10k\"; should be 10000")), "{msgs:?}");
    assert!(msgs.iter().any(|m| m.contains("did you mean resistance?")), "{msgs:?}");
    assert!(entry.has_errors());
    assert_eq!(
        kicad_http::category_parts(&w.index, "resistor"),
        serde_json::json!([]),
        "parts with errors are not served"
    );
    assert!(w.index.problems.iter().any(|p| p.part.as_deref() == Some(entry.part.id.as_str())));
}

// ---------------------------------------------------------------- Milestone 3

use kicatalog_core::kicad_config::{KicadSetup, Status};
use kicatalog_core::schematic::{self, FindingKind};

/// The Milestone 0 schematic (saved by KiCad 10.0.8), retargeted at this world's parts:
/// p1 -> an existing part, p2 -> a part renamed since placement, others unknown.
fn m0_project(w: &World, p1: &str, p2: &str) -> PathBuf {
    let src =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/m0_design.kicad_sch")).unwrap();
    let text = src
        .replace("M0_HTTP:", "KiCatalog:")
        .replace("\"KiCatalog_ID\"", "\"KiCatalog_Part\"")
        .replace("\"kc-p1\"", &format!("\"{p1}\""))
        .replace("\"kc-p2\"", &format!("\"{p2}\""));
    let dir = w.repo.root().parent().unwrap().join("project");
    write(&dir.join("design.kicad_sch"), &text);
    write(&dir.join("design.kicad_pro"), "{}\n");
    dir
}

#[test]
fn schematic_lint_classifies_placed_symbols() {
    let mut w = World::with_imports();
    w.run(|cx, _| ops::create_library(cx, Kind::Symbol, "M0_Visible"));
    let a = resistor_input(&w, "RC0603FR-0710KL", "10k");
    w.run(|cx, _| ops::save_part(cx, &a));
    let b = resistor_input(&w, "ERJ-3EKF1001V-NEW", "1k");
    w.run(|cx, _| ops::save_part(cx, &b));
    let id_a = w.index.part_by_mpn("RC0603FR-0710KL").unwrap().part.id.clone();
    let id_b = w.index.part_by_mpn("ERJ-3EKF1001V-NEW").unwrap().part.id.clone();
    let project = m0_project(&w, &id_a, &id_b);

    let report = schematic::lint_project(&w.index, "KiCatalog", &project.join("design.kicad_pro")).unwrap();
    let kinds = |k: FindingKind| report.findings.iter().filter(|f| f.kind == k).count();
    assert_eq!(kinds(FindingKind::Renamed), 1, "{:#?}", report.findings);
    assert_eq!(kinds(FindingKind::Stale), 1, "placed RC0603 still has the M0 footprint");
    assert_eq!(kinds(FindingKind::UnknownPart), 3, "kc-p3, kc-p6, kc-p7 are not in this library");
    assert_eq!(kinds(FindingKind::Atomic), 2, "two unannotated M0_Visible:C_M0V placed directly");
    assert_eq!(kinds(FindingKind::Unmanaged), 0);
    let renamed = report.findings.iter().find(|f| f.kind == FindingKind::Renamed).unwrap();
    assert_eq!(renamed.lib_id, "KiCatalog:ERJ-3EKF1001V");
    assert_eq!(renamed.relink_to.as_deref(), Some("KiCatalog:ERJ-3EKF1001V-NEW"));
    let stale = report.findings.iter().find(|f| f.kind == FindingKind::Stale).unwrap();
    assert!(stale.message.contains("Footprint"), "{}", stale.message);
    assert!(report.parts_used.contains_key(&id_a) && report.parts_used.contains_key(&id_b));
    assert!(!report.open_in_kicad);
}

#[test]
fn relink_rewrites_only_the_renamed_part() {
    let mut w = World::with_imports();
    let a = resistor_input(&w, "RC0603FR-0710KL", "10k");
    w.run(|cx, _| ops::save_part(cx, &a));
    let b = resistor_input(&w, "ERJ-3EKF1001V-NEW", "1k");
    w.run(|cx, _| ops::save_part(cx, &b));
    let id_a = w.index.part_by_mpn("RC0603FR-0710KL").unwrap().part.id.clone();
    let id_b = w.index.part_by_mpn("ERJ-3EKF1001V-NEW").unwrap().part.id.clone();
    let project = m0_project(&w, &id_a, &id_b);
    let sch = project.join("design.kicad_sch");
    let before = std::fs::read_to_string(&sch).unwrap();
    // Backups live outside the project (the app uses its own data folder).
    let backups = project.parent().unwrap().join("relink-backups");

    // Refused while KiCad has the project open.
    write(&project.join("~design.kicad_pro.lck"), "");
    assert!(schematic::relink_project(&w.index, "KiCatalog", &project, &backups).is_err());
    std::fs::remove_file(project.join("~design.kicad_pro.lck")).unwrap();

    let changes = schematic::relink_project(&w.index, "KiCatalog", &project, &backups).unwrap();
    assert_eq!(changes, vec!["design.kicad_sch: KiCatalog:ERJ-3EKF1001V -> KiCatalog:ERJ-3EKF1001V-NEW"]);
    let after = std::fs::read_to_string(&sch).unwrap();
    let changed: Vec<(&str, &str)> = before.lines().zip(after.lines()).filter(|(x, y)| x != y).collect();
    assert_eq!(before.lines().count(), after.lines().count());
    assert_eq!(changed.len(), 4, "cache name, 2 unit names, 1 lib_id: {changed:#?}");
    assert!(after.contains("(lib_id \"KiCatalog:ERJ-3EKF1001V-NEW\")"));
    assert!(after.contains("(symbol \"ERJ-3EKF1001V-NEW_1_1\""));
    assert!(!after.contains("\"KiCatalog:ERJ-3EKF1001V\""));
    assert!(after.contains("\r\n"), "CRLF line endings kept");
    assert_eq!(std::fs::read_to_string(backups.join("design.kicad_sch")).unwrap(), before);
    let report = schematic::lint_project(&w.index, "KiCatalog", &project).unwrap();
    assert!(report.findings.iter().all(|f| f.kind != FindingKind::Renamed));
}

/// A fake KiCad 10 config folder shaped like the user's (old disabled KiCatalog entries).
fn fake_kicad_config(dir: &Path) {
    write(
        &dir.join("kicad_common.json"),
        "{\n  \"environment\": {\n    \"vars\": null\n  },\n  \"graphics\": {\n    \"scale\": 1.0,\n    \"tiny\": 1e-05\n  },\n  \"zeta\": [\n    1,\n    2\n  ]\n}\n",
    );
    write(
        &dir.join("sym-lib-table"),
        "(sym_lib_table\r\n\t(version 7)\r\n\t(lib (name \"KiCad\") (type \"Table\") (uri \"C:/KiCad/template/sym-lib-table\") (options \"\") (descr \"KiCad Default Libraries\"))\r\n\t(lib (name \"KiCatalog\") (type \"Table\") (uri \"${KICATALOG}/sym-lib-table\") (options \"\") (descr \"old\") (disabled) (hidden))\r\n)\r\n",
    );
    write(
        &dir.join("fp-lib-table"),
        "(fp_lib_table\r\n\t(version 7)\r\n\t(lib (name \"KiCad\") (type \"Table\") (uri \"C:/KiCad/template/fp-lib-table\") (options \"\") (descr \"KiCad Default Libraries\"))\r\n\t(lib (name \"KiCatalog\") (type \"Table\") (uri \"${KICATALOG}/fp-lib-table\") (options \"\") (descr \"old\") (disabled))\r\n)\r\n",
    );
}

#[test]
fn kicad_setup_checks_and_applies() {
    let w = World::new();
    let cfg = w.repo.root().parent().unwrap().join("kicad-config");
    fake_kicad_config(&cfg);
    let setup = KicadSetup {
        config_dir: Some(cfg.clone()),
        repo_root: w.repo.root().to_path_buf(),
        httplib_path: cfg.parent().unwrap().join("kicatalog/kicatalog.kicad_httplib"),
        port: 7766,
        http_nickname: "KiCatalog".into(),
        skip_running_check: true,
    };
    let report = setup.check().unwrap();
    let status = |k: &str| report.items.iter().find(|i| i.key == k).unwrap().status.clone();
    assert_eq!(status("httplib_file"), Status::Missing);
    assert_eq!(status("path_var"), Status::Missing);
    assert_eq!(status("sym_table_entry"), Status::Missing);
    assert_eq!(status("http_entry"), Status::Differs, "an old Table entry squats on the nickname");
    // One per table: the old symbol entry squats on the HTTP nickname, the old footprint
    // entry duplicates KiCatalog_Libraries.
    assert_eq!(report.removals.len(), 2, "{:?}", report.removals);
    assert!(report.notes.is_empty(), "json round-trips exactly: {:?}", report.notes);
    assert!(!report.all_ok);

    let backups = cfg.parent().unwrap().join("backups");
    let changes = setup.apply(&backups).unwrap();
    assert!(changes.iter().any(|c| c.contains("removed KiCatalog")), "{changes:?}");
    let report = setup.check().unwrap();
    assert!(report.all_ok, "{:#?}", report);

    let sym = std::fs::read_to_string(cfg.join("sym-lib-table")).unwrap();
    assert!(
        sym.contains("\t(lib (name \"KiCad\") (type \"Table\") (uri \"C:/KiCad/template/sym-lib-table\")"),
        "{sym}"
    );
    assert!(sym.contains("(lib (name \"KiCatalog_Libraries\") (type \"Table\") (uri \"${KICATALOG}/sym-lib-table\") (options \"\") (descr \"KiCatalog atomic libraries (managed by KiCatalog)\") (hidden))"), "{sym}");
    assert!(sym.contains("(lib (name \"KiCatalog\") (type \"HTTP\")"), "{sym}");
    assert!(!sym.contains("(disabled)") && sym.contains("\r\n"), "{sym}");
    let fp = std::fs::read_to_string(cfg.join("fp-lib-table")).unwrap();
    assert!(
        fp.contains("(name \"KiCatalog_Libraries\")")
            && !fp.contains("(name \"KiCatalog\")")
            && !fp.contains("(hidden)"),
        "{fp}"
    );
    let common = std::fs::read_to_string(cfg.join("kicad_common.json")).unwrap();
    assert!(common.contains("\"tiny\": 1e-05"), "numbers keep their text: {common}");
    assert!(common.find("\"environment\"").unwrap() < common.find("\"zeta\"").unwrap(), "key order kept");
    assert!(
        common
            .contains(&format!("\"KICATALOG\": {}", serde_json::to_string(&w.repo.root().to_string_lossy()).unwrap()))
    );
    assert!(backups.join("kicad_common.json").is_file() && backups.join("sym-lib-table").is_file());
    assert!(setup.apply(&backups).unwrap().is_empty(), "second apply changes nothing");
}
