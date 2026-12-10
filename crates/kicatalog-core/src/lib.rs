//! Core of KiCatalog: the library repo model, indexer, file operations, stock-library
//! import, previews and git integration. Everything here is synchronous and headless; the
//! server crate wraps it in an HTTP API.

pub mod error;
pub mod footprint;
pub mod fsutil;
pub mod git;
pub mod index;
pub mod kicad;
pub mod kicad_config;
pub mod kicad_http;
pub mod ops;
pub mod parts;
pub mod preview;
pub mod registry;
pub mod repo;
pub mod schematic;
pub mod stock;
pub mod symbol;
pub mod table;
pub mod units;

pub use error::{Error, Result};
pub use index::Index;
pub use kicad::KicadInstall;
pub use repo::LibraryRepo;

/// Hidden property that gives every managed symbol and footprint a stable identity.
/// Parts link to atomics through this value, so renames and moves never break links.
pub const UID_PROPERTY: &str = "KiCatalog_UID";

/// Path variable used in the repo's library tables and 3D model paths. KiCad must define it
/// (Preferences > Configure Paths) as the library repo's root folder.
pub const PATH_VAR: &str = "KICATALOG";

/// Hidden field carried by every part placed from the KiCatalog HTTP library (the part's
/// id). The schematic check uses it to tell managed parts from directly placed atomics.
pub const PART_FIELD: &str = "KiCatalog_Part";

/// Symbol vs footprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Symbol,
    Footprint,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Symbol => "symbol",
            Kind::Footprint => "footprint",
        }
    }
}

pub fn new_uid() -> String {
    uuid::Uuid::new_v4().to_string()
}
