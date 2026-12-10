//! KiCad library tables (`sym-lib-table`, `fp-lib-table`), edited losslessly.

use std::path::{Path, PathBuf};

use kicad_sexpr::{Atom, Document, Layout, List};
use serde::Serialize;

use crate::{Error, Kind, Result, fsutil};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TableEntry {
    pub name: String,
    pub lib_type: String,
    pub uri: String,
    pub descr: String,
    pub hidden: bool,
    pub disabled: bool,
}

pub struct LibTable {
    path: PathBuf,
    doc: Document,
}

fn root_head(kind: Kind) -> &'static str {
    match kind {
        Kind::Symbol => "sym_lib_table",
        Kind::Footprint => "fp_lib_table",
    }
}

fn entry_of(l: &List) -> TableEntry {
    let field = |h: &str| l.find(h).and_then(|x| x.value(1)).map(|v| v.into_owned()).unwrap_or_default();
    TableEntry {
        name: field("name"),
        lib_type: field("type"),
        uri: field("uri"),
        descr: field("descr"),
        hidden: l.find("hidden").is_some(),
        disabled: l.find("disabled").is_some(),
    }
}

impl LibTable {
    /// Load a table, or start an empty one if the file does not exist yet.
    pub fn load(path: &Path, kind: Kind) -> Result<LibTable> {
        let doc = if path.exists() {
            fsutil::read_doc(path)?
        } else {
            Document::new(List::new(root_head(kind)).with_list(List::new("version").with_atom(Atom::number(7.0))))
        };
        if doc.root.head() != Some(root_head(kind)) {
            return Err(Error::Invalid(format!("{} is not a {} library table", path.display(), kind.label())));
        }
        Ok(LibTable { path: path.to_path_buf(), doc })
    }

    pub fn entries(&self) -> Vec<TableEntry> {
        self.doc.root.find_all("lib").map(entry_of).collect()
    }

    pub fn get(&self, name: &str) -> Option<TableEntry> {
        self.entries().into_iter().find(|e| e.name == name)
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.doc
            .root
            .items
            .iter()
            .position(|i| i.node.as_list().is_some_and(|l| l.head() == Some("lib") && entry_of(l).name == name))
    }

    /// Add an entry, or update the uri of an existing one. Returns true if changed.
    pub fn upsert(&mut self, name: &str, uri: &str, descr: &str) -> bool {
        if let Some(pos) = self.position(name) {
            let lib = self.doc.root.items[pos].node.as_list_mut().expect("lib is a list");
            let uri_list = lib.find_mut("uri").expect("lib entries have a uri");
            if uri_list.value(1).as_deref() == Some(uri) {
                return false;
            }
            uri_list.set_atom(1, Atom::string(uri));
            return true;
        }
        let lib = List::new("lib")
            .with_list(List::new("name").with_atom(Atom::string(name)))
            .with_list(List::new("type").with_atom(Atom::string("KiCad")))
            .with_list(List::new("uri").with_atom(Atom::string(uri)))
            .with_list(List::new("options").with_atom(Atom::string("")))
            .with_list(List::new("descr").with_atom(Atom::string(descr)));
        self.doc.root.push_list(lib, Layout::Inline);
        true
    }

    /// Create or replace an entry with exactly these settings (never disabled). Returns
    /// true if the table changed.
    pub fn put(&mut self, name: &str, lib_type: &str, uri: &str, descr: &str, hidden: bool) -> bool {
        let want = TableEntry {
            name: name.into(),
            lib_type: lib_type.into(),
            uri: uri.into(),
            descr: descr.into(),
            hidden,
            disabled: false,
        };
        if self.get(name).is_some_and(|e| e == want) {
            return false;
        }
        let mut lib = List::new("lib")
            .with_list(List::new("name").with_atom(Atom::string(name)))
            .with_list(List::new("type").with_atom(Atom::string(lib_type)))
            .with_list(List::new("uri").with_atom(Atom::string(uri)))
            .with_list(List::new("options").with_atom(Atom::string("")))
            .with_list(List::new("descr").with_atom(Atom::string(descr)));
        if hidden {
            lib = lib.with_list(List::new("hidden"));
        }
        match self.position(name) {
            Some(pos) => {
                self.doc.root.remove(pos);
                self.doc.root.insert_list(pos, lib, Layout::Inline);
            }
            None => self.doc.root.push_list(lib, Layout::Inline),
        }
        true
    }

    pub fn remove(&mut self, name: &str) -> bool {
        match self.position(name) {
            Some(pos) => {
                self.doc.root.remove(pos);
                true
            }
            None => false,
        }
    }

    pub fn rename(&mut self, old: &str, new: &str, new_uri: &str) -> bool {
        let Some(pos) = self.position(old) else { return false };
        let lib = self.doc.root.items[pos].node.as_list_mut().expect("lib is a list");
        if let Some(n) = lib.find_mut("name") {
            n.set_atom(1, Atom::string(new));
        }
        if let Some(u) = lib.find_mut("uri") {
            u.set_atom(1, Atom::string(new_uri));
        }
        true
    }

    pub fn save(&self) -> Result<()> {
        fsutil::write_doc(&self.path, &self.doc)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}
