# KiCatalog Library Manager

## Purpose

KiCad has no built-in equivalent of Altium's managed component system, where symbols,
footprints, and parts are separate things and many parts can share one symbol or footprint,
all managed through a GUI. This project builds that workflow around KiCad 10 as a local
companion app.

The goals:

- Maintain one curated, personal library of **atomic** symbols, footprints, and 3D models,
  copied in selectively from KiCad's stock libraries rather than adopting the default
  libraries wholesale.
- Define **parts** (MPN, manufacturer, parameters) that each reference one atomic symbol and
  one footprint, with many parts able to share the same ones.
- Create and link everything through a GUI with search and previews. Library paths are never
  typed by hand.
- Use the parts from KiCad's normal symbol chooser, with fast browsing and no manual file
  juggling.
- Make sure atomic symbols can never be placed directly in a schematic by accident. Only
  parts should be placeable.
- Keep the whole library in plain text under git, and stay independent of any particular
  inventory or ERP tool.

Everything below is a starting design, not a requirement. The architecture, language,
frameworks, and file formats are all open to change if something better turns up,
especially after the Milestone 0 experiments. The goals above matter more than any specific
mechanism used to reach them. Where the design below is a decision rather than a guess, it
says so.

## System overview

Three pieces run on the user's machine:

1. **Library repo** (its own git repo, separate from this software repo). Contains atomic
   symbol libraries, footprint libraries, 3D models, part definition files, and a KiCad
   "library maintenance" project. This is the source of truth.
2. **This app** (the software repo). Reads and edits the library repo, serves a web GUI, and
   serves KiCad a local HTTP library.
3. **KiCad**, configured to use the app's HTTP library for parts, with the atomic libraries
   hidden from the chooser.

```
 KiCad 10 --(HTTP library API, localhost)--> app --(read/write files, git)--> library repo
    ^                                          ^
    |                                          +-- web GUI (browser): browse, create, manage
    +-- atomic libs registered as hidden       +-- shells out to kicad-cli for previews
```

### Library repo layout (proposal)

```
symbols/    atomic symbol libraries (.kicad_symdir preferred: one file per symbol,
            fewer merge conflicts; fall back to .kicad_sym if symdir proves awkward)
footprints/ *.pretty libraries
models/     3D models (consider Git LFS)
parts/      one text file (YAML or similar) per part, so diffs and merges stay clean
registry/   parameter registry and per-part-type templates
maintenance-project/   KiCad project used to edit atomic libraries (see below)
```

Generated files (search index, previews, caches) are not committed.

### Parts and data model

- A part has an MPN, manufacturer, a part type, typed parameters, a link to one symbol and
  one footprint, and optionally a datasheet and 3D model.
- Links to symbols and footprints use **stable internal IDs**, not paths, so renaming or
  moving a library item updates the index without breaking parts. Only the GUI writes these links.
- MPN is the join key to the outside world (BOM export, any inventory tool). No inventory
  system is integrated or required.
- Source of truth is plain text under git. An in-memory index may be enough; an optional
  SQLite file, rebuilt on startup and never committed, is allowed if search needs it.

### Parameter registry

Aim: one name per concept, no drift.

- A central registry of canonical parameters, each with a type, unit, and optional allowed
  values (for example resistance, tolerance, power rating, package, dielectric).
- Per-part-type templates list which parameters apply and which are required. The part form
  shows only those.
- Numeric values are stored in base units (10k stored as 10000 ohms) and the display text is
  generated, so searching and sorting are reliable.
- An alias map translates distributor parameter names into canonical ones. Unmapped names
  are flagged for review, never silently added.
- One export mapping table decides which parameters go to KiCad, under what field name, and
  whether they are visible on the schematic.
- A cleanup view lists near-duplicate names and values that do not fit their type.

Draft registry (to be reviewed and edited; `*` means required):

```yaml
common:      mpn*, manufacturer*, datasheet, package*, mounting* [smd|tht], temp_range
resistor:    resistance* (ohm), tolerance* (%), power* (W), tempco (ppm/C),
             technology [thick film|thin film|metal film|wirewound]
capacitor:   capacitance* (F), tolerance* (%), voltage_rating* (V),
             dielectric* [C0G|X7R|X5R|Y5V|electrolytic|tantalum|film]
inductor:    inductance* (H), current_rating* (A), saturation_current (A), dcr (ohm),
             tolerance (%), shielded (bool)
diode:       type* [signal|schottky|zener|tvs|led|rectifier], reverse_voltage* (V),
             forward_current (A), forward_voltage (V), zener_voltage (V, zener only)
connector:   series*, pitch* (mm), positions* (int), rows, orientation, gender
generated:   Value string and description per type, for example
             "RES {resistance} {tolerance}% {power} {package}"
kicad_export visible on schematic: Reference, Value. Hidden fields: MPN, manufacturer,
             datasheet, tolerance, power, voltage rating, and so on.
```

More types (ICs, transistors, crystals, switches, relays) can be added.

### KiCad integration

**HTTP library server (decision).** The app serves the KiCad HTTP library API on localhost
and provides a `.kicad_httplib` file to add to KiCad's symbol library table. Endpoints
KiCad uses: `GET /kicad/v1/`, `categories.json`, `parts/category/{id}.json`,
`parts/{id}.json`.

- Categories map to part types (resistors, capacitors, and so on) and appear as libraries
  in the symbol chooser. A nickname starting with a symbol sorts first.
- Part `name` is the chooser entry (MPN or a generated readable name). `description` is a
  one-line spec summary and is searchable. `keywords` for synonyms.
- Part fields are name/value/visible triples. Only Reference and Value are visible on the
  schematic; the rest are hidden fields that still reach the BOM.
- A part record also carries a symbol ID string, exclude-from-BOM/board/sim flags, and
  footprint filters.
- Serving from localhost removes network lag. KiCad still caches responses with a timeout;
  keep the timeout low during development.

**Hiding atomics.** The global library tables list atomic libraries as hidden so they never
appear in the chooser. A "library maintenance" KiCad project has a project-level library
table listing the same libraries as visible, for editing symbols and footprints. The app can
launch that project. The app may write `sym-lib-table` and `fp-lib-table` directly because
the GUI's hidden-flag handling has had save bugs. Hiding is not a hard lock; an optional
lint can scan `.kicad_sch` files for atomic symbols placed directly (for example, a placed
symbol that lacks the part ID field every managed part carries). Verify first how KiCad
records the library ID of a symbol placed from an HTTP library.

**Previews.** `kicad-cli sym export svg` and `kicad-cli fp export svg` render symbol and
footprint previews for the GUI pickers.

### Application shell and platform support

**Must be cross-platform: Windows, macOS, and Linux.** Every part of the design (paths,
launching KiCad and `kicad-cli`, locating KiCad's config folder and library tables, file
watching, git, packaging, tray behavior) has to work on all three. Avoid shell-specific
scripts and hard-coded paths; use the platform's config and data directories; locate the
KiCad executables per platform and let the user override the location. Test on all three, or
at minimum keep platform-specific code isolated and documented.

**Structure.** A backend process exposes one localhost API. It serves both the KiCad HTTP
library and the GUI's own endpoints. The GUI is a client of that API, so it works the same in
a browser tab or inside a desktop window. This keeps the core headless and testable, and the
shell replaceable.

**UI style.** Minimal and dense, in the spirit of KiCad's own UI: panels, a tree on the
left, preview in the middle, properties on the right, little decoration.

**Standalone desktop app required.** The end product is an installed desktop application,
not a website opened in a browser. A browser tab is acceptable only as a development
convenience.

**Stack (open to change).** Plain Svelte with Vite (not SvelteKit) is the preferred UI
framework, but nothing else is fixed. Shell and backend candidates:

- Tauri with a Rust backend: small, light, single binary; best fit for an always-on tray
  app. Downside: backend is Rust.
- Electron with TypeScript throughout: one language, mature cross-platform tray support,
  identical rendering everywhere. Downside: large install size and memory use (Electron's
  reputation is a concern for a background app).
- Tauri shell with a TypeScript or Python sidecar backend: light shell, familiar backend
  language, but packaging the sidecar on three platforms is extra work.
- Others (Wails/Go, Qt, Flutter, .NET) if one turns out clearly better.

Choose after the Milestone 0 spikes, weighing install size, background memory use, tray
behavior on each OS, and how easy the backend is to maintain. Develop first as backend plus
a browser tab with hot reload, then add the desktop shell. Webview differences between
platforms matter with Tauri (system webviews differ on Windows, macOS, and Linux); keep the
UI to plain SVG and standard web features.

**Tray / background process (required).** KiCad only sees the parts while the server is
running, so the app must keep running after its window is closed:

- Run as a tray (Windows notification area, macOS menu bar, Linux system tray) process.
  Closing the window hides it; quitting is an explicit tray menu action.
- Tray menu: open the GUI, server status (running, port, errors), launch the maintenance
  KiCad project, pull and push, quit.
- Optional start at login on each platform, off by default and togglable in settings.
- Single instance: starting a second copy focuses the existing one.
- Fixed, configurable localhost port, bound to 127.0.0.1 only, so the `.kicad_httplib`
  file stays valid across restarts.
- If the server is down, KiCad should fail gracefully; document what the user sees.
- Linux caveat: some desktop environments (notably GNOME) need an extension or have
  limited tray support. Verify the behavior and provide a fallback (for example a plain
  window or a CLI/service mode).
- Consider a headless mode (CLI or system service) for running without a GUI.

### GUI

A local web UI, served by the backend and shown in the desktop shell or a browser tab.
Features:

- Browser of every atomic symbol and footprint, with search, previews, and "used by" counts
  and orphan detection.
- Part editor: pick the symbol and footprint from the browser, fill template parameters
  with typed inputs, save.
- Library file manager: create libraries (the app creates the folders and registers them in
  the lib tables), create, rename, move, copy, and delete symbols and footprints, update
  parts that reference them, and warn when saved schematics use the item.
- Import a single symbol or footprint from KiCad's stock libraries, along with its 3D model
  and corrected paths.
- Health checks: missing models, duplicate names, broken references in either direction.
- Optional lookup from an MPN against Mouser (Search API, key by request) or Digi-Key
  (Product Information API v4, OAuth2) to fill manufacturer, description, datasheet, and
  package. Check each service's terms before caching data. Keys live in environment
  variables, never in the repo.

Drawing symbols and footprints stays in KiCad's own editors.

### Git

- The app calls the `git` command and relies on the machine's existing credentials, so
  private repos work without the app handling passwords.
- It auto-commits locally after each user action with a descriptive message, which gives
  undo. It shows status (clean, dirty, ahead, behind) and offers Pull and Push buttons.
  Pushing is never automatic. It refuses to edit during a merge or with conflicts.
- Branching, merging, and review stay with external tools (GitHub Desktop, CLI). The app
  works on whatever branch is checked out.
- Multi-user: each person clones the library repo and runs their own app, which serves
  their clone to their own KiCad. Library paths in tables use an environment variable
  (for example `${MYLIB}`) and the app generates machine-specific tables. One file per
  symbol and per part keeps conflicts rare.
- Never modify a library file that is open in KiCad; warn instead. Always have a git commit
  or backup before the app rewrites KiCad files.

## Known facts and open questions

Verify these empirically in Milestone 0 and replace each with what is observed.

- UNVERIFIED: whether adding parts to an existing HTTP category needs no KiCad reload, and
  whether new categories need an Eeschema reload (one source says category lists are cached).
- UNVERIFIED: how the symbol chooser displays custom fields from an HTTP library part.
- Observed: in the current KiCad build, libraries hidden with the Visible flag do not show up
  in the Symbol Editor (older versions did show them). Document the exact behavior and
  whether the maintenance-project approach fixes it.
- UNVERIFIED: whether a project-level library table entry overrides a global entry with the
  same nickname.
- Known: the IPC API in KiCad 9 and 10 is PCB-editor only. `open_library_item` works only
  for footprints and requires the footprint editor to be open already.
- No known way to open a specific symbol in the Symbol Editor from outside. Fallbacks:
  launch the maintenance project and copy the item name to the clipboard; check whether
  double-clicking a file in the project manager tree opens it in the matching editor;
  consider desktop UI automation only as a last resort.
- UNVERIFIED: whether a Python library such as `kiutils` handles KiCad 10 files and
  `.kicad_symdir`. If not, write a small S-expression reader and writer and test it against
  real libraries.
- Open: whether a SQLite index is needed at all. Decide once library size is known.
- Open: backend language (Rust, TypeScript, or Python) and whether Tauri is the right shell.
  The UI-as-client-of-a-localhost-API structure is the part to keep.
- Open: tray support quality per platform, especially Linux desktop environments.

## Milestones

0. **Spikes.** Fake HTTP library with a few parts: observe the chooser, field display, and
   caching. Hidden-library behavior. Editor-launch options. Symdir support. Check KiCad
   version (use the latest 10.0.x; point releases fixed HTTP and database library bugs).
1. Library indexer, file manager, and previews.
2. Parameter registry, part editor, and HTTP server backed by real data.
3. Maintenance project, library table management, and placement lint.
4. Optional distributor lookups.

## Working conventions

- Prefer small, testable pieces. Write tests for parsers and writers using real library files.
- Treat KiCad file formats as external: round-trip them without loss, and diff before and
  after writes.
- Keep API keys and machine-specific paths out of the repo.
- Everything must work on Windows, macOS, and Linux: no platform-specific assumptions in
  paths, line endings, process launching, or shell commands.
- If a decision in this document turns out wrong or a better framework or approach appears,
  change course and update this file.