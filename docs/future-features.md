# Possible future features

A list of candidate features. Nothing here is decided or scheduled.

## Requested

### Library conventions editor
A place to define the library's house rules, stored as text in the library repo
(e.g. `registry/conventions.toml`) and enforced by the health check.

- **Naming rules** for symbols, footprints, libraries, and 3D models, per kind and optionally
  per library:
  - allowed characters, case, and separators (today "no spaces in symbol names" is hard-coded);
  - templates or patterns, for example footprints as
    `{type}_{package}_{size_metric}` following IPC-7351, or symbols as `{function}_{variant}`;
  - reserved prefixes and suffixes.
- **Required properties**: for example, every symbol has a Description and a datasheet;
  every footprint has a 3D model, a courtyard, and a fab outline.
- **Graphic and electrical rules** that can be checked from the files:
  - symbols: pin length, 100 mil pin grid, text sizes, and reference prefix per library;
  - footprints: required layers (F.CrtYd, F.Fab, F.SilkS), text size and thickness,
    `Reference`/`Value` placement, and SMD vs THT attributes matching the pads.
- **Health check integration**: each rule violation becomes a problem with severity, and
  some get a fix (for example "Rename to convention", which is a batch rename).
- Apply the rules at create, rename, and import time. Suggest the conforming name instead of
  silently renaming.
- An editor UI with a live preview of which items would fail.

### Default convention presets based on published standards
Ship ready-made convention sets that a new library can start from, so nobody has to invent
rules from scratch. Each preset rule should say which document it comes from, and the editor
should link to it.

The useful sources are below. They are cited here only by title and topic. Before
implementing, check which edition is current and take every rule and number from the
document itself, never from memory. IPC, IEC, and ASME standards are paid documents;
KiCad's convention is free.

- **KiCad Library Convention (KLC)**, https://klc.kicad.org: the rules KiCad's own stock
  libraries follow (symbol, footprint, and 3D model naming, graphics, and properties).
  This is the natural default, since stock imports already follow it.
- **IPC-7351**, *Generic Requirements for Surface Mount Design and Land Pattern Standard*:
  - SMD land pattern (pad) geometry;
  - a systematic footprint naming scheme built from package family, body dimensions,
    height, and density level;
  - three density levels (most, nominal, least) that control pad size and courtyard.
- **IPC-2221**, *Generic Standard on Printed Board Design*, and **IPC-2222**, *Sectional
  Design Standard for Rigid Organic Printed Boards*: general board design rules, including
  through-hole land and hole sizing.
- **IEC 61188-7**, *Electronic component zero orientation for CAD library construction*:
  the default rotation and pin-1 orientation of footprints, which matters for
  pick-and-place files.
- **JEDEC JEP95**, *JEDEC Registered and Standard Outlines for Semiconductor Devices*:
  standard package outlines and names.
- Schematic symbols and reference designators:
  - **IEEE 315**, *Graphic Symbols for Electrical and Electronics Diagrams*;
  - **IEC 60617**, *Graphical symbols for diagrams*;
  - **ASME Y14.44**, *Reference Designations for Electrical and Electronics Parts and
    Equipment* (reference prefixes such as R, C, and U);
  - **IEC 81346**, reference designation principles; mostly relevant to industrial and
    system-level designs.

Possible presets: "KiCad stock (KLC)" as the default, "IPC-7351 footprint naming", and
"IEC symbols / ASME reference designators". Each can be mixed and overridden per library.
A "why" link on each health-check problem would point to the rule's source.

### Deeper, abstracted git interface (Altium-style)
Hide git terms behind library concepts, and stop committing every action automatically.

- **Pending changes**: edits collect as uncommitted changes, grouped by item (symbol,
  footprint, 3D model, part) rather than by file. Review them, then **commit with a
  message**, choosing all or some items. Make auto-commit a setting: on (today) or off.
- **Per-item history**: a timeline for each symbol, footprint, model, or part, with author,
  date, and message, built from `git log --follow` on its files. It follows renames
  through the `KiCatalog_UID`.
- **Visual diffs**: before and after previews of a symbol or footprint (rendered SVGs side
  by side or overlaid), and field-level diffs for parts.
- **Revert one item** to an earlier version without touching anything else.
- **Lifecycle and revisions**, as in Altium's managed components: states such as Draft,
  Released, and Obsolete per part, with a revision number that increases on release.
  Released items can only change through a new revision. Use git tags or a field in the
  part file.
- **Outside changes view**: show what changed in KiCad since the last commit, with
  per-item "commit" or "discard".
- Pull and push with clear status (ahead, behind, conflicts) and guidance when a merge is
  needed. Branching stays with external tools.

## Other candidates

### Library and parts
- **Parametric search and filters** in the parts table (resistance range, package,
  tolerance), using the base-unit values.
- **Series generator**: create a whole E-series of resistors or capacitors from one
  template part (E24 0603 1% 0.1 W, for example).
- **Bulk part editing**: change one parameter on many parts.
- **Part import from CSV** or a distributor BOM export.
- **Distributor lookup** (Milestone 4): Mouser and Digi-Key, filling manufacturer,
  datasheet, package, and description.
- **Pin and pad mapping view**: a symbol's pins next to the footprint's pads for a part,
  highlighting mismatches.
- **3D model preview** in the footprint panel, and a check that the model's position and
  rotation look sane.
- **Import from vendor libraries** (SnapEDA/Ultra Librarian/SamacSys archives): unpack,
  normalise, assign ids, and bind models.
- **Batch operations in the library tree**: multi-select for move, copy, and delete.
- **Footprint name and pad-count checks** against the part's package parameter.
- **Datasheet caching**: optionally store PDFs in the repo or Git LFS, subject to licensing.

### KiCad integration
- **File watcher** so KiCad edits appear without Rescan.
- **Detect library files open in KiCad** and warn before rewriting them.
- **Warn before deleting an atomic** that saved schematics use (needs the project scan).
- **BOM export** keyed by MPN, with a quantity roll-up across known projects.
- **Remote Symbols panel** (KiCad 10.0.6+): a parametric part search inside Eeschema,
  served by this app (spike pending).
- **Open in editor**: IPC API spike for `showSymbolEditor` and `showFootprintEditor`.

### App shell
- Tauri desktop shell with tray, single instance, and optional start at login (Milestone 1
  leftover).
- Headless or service mode for running without a GUI.
- Verify behaviour on macOS and Linux (config paths, tray support).
- Undo for the last operation (revert its commit).
