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
sym-lib-table, fp-lib-table   nested tables listing the atomic libraries; referenced from
            KiCad's global tables by one hidden "KiCatalog" Table entry (see Hiding atomics)
maintenance-project/   optional; M0 showed it is not needed for editing hidden libraries
```

KiCad 10 itself ships each stock symbol library in both formats, as a `.kicad_sym` file and
as a `.kicad_symdir` folder, and its stock table points at the `.kicad_sym` files. A
`.kicad_symdir` registered as `(type "KiCad")` works in the chooser, in the Symbol Editor,
for HTTP-part symbol resolution, and in `kicad-cli`.

Generated files (search index, previews, caches) are not committed.

### Parts and data model

- A part has an MPN, manufacturer, a part type, typed parameters, a link to one symbol and
  one footprint, and optionally a datasheet and 3D model.
- Links to symbols and footprints use **stable internal IDs**, not paths, so renaming or
  moving a library item updates the index without breaking parts. Only the GUI writes these links.
  Decision (Milestone 1): each atomic symbol and footprint carries its ID in a hidden
  `KiCatalog_UID` property (a UUID) inside its own file. Embedding it means a rename done in
  KiCad's own editors keeps the link. Rules:
  - Copying an item gives the copy a new ID; moving or renaming keeps the ID.
  - A duplicated ID (for example from copying inside KiCad) is a health error, fixed with
    "New id".
  - Items without an ID are reported and get one on request.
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

**As implemented (Milestone 2).**
- **Registry files.** The draft above is implemented as written. It lives in the library
  repo as `registry/parameters.toml`, `part-types.toml`, `kicad-export.toml`, and
  `aliases.toml`. `kicatalog init` (or the "Create registry files" fix) seeds them from
  `crates/kicatalog-core/registry-defaults/`. Two deviations:
  - The diode parameter `type` is named `diode_type`, because parameter names are global
    and `type` would clash with the part type.
  - The resistor description template drops the literal `%`, because `{tolerance}`
    already prints it.
- **TOML, not YAML.** YAML turns a package code like `0603` into a number, which would
  corrupt exactly the kind of data stored here. TOML has no such trap and has maintained
  Rust crates (`toml`, `toml_edit`).
- **Part files.** One file per part, `parts/<type>/<MPN>.toml`, containing:
  - `id` (UUID), `type`, `mpn`, `manufacturer`, `datasheet`;
  - `symbol` and `footprint`, each the `KiCatalog_UID` of the item, followed by a
    `# Lib:Name` comment;
  - optional `value`, `description`, and `keywords` overrides;
  - `[params]`, holding numbers in base units with a display comment
    (`resistance = 10000.0 # 10kΩ`).

  Files are written with `toml_edit`, so user comments and key order survive edits. The
  comments are hints, rewritten on each save.
- **Units.** Input accepts `10k`, `4k7`, `4R7`, `100n`, `100nF`, `2.2u`/`µ`, `1e-7`, and
  `1%`. Numbers are parsed via the decimal string, so `100n` is stored as exactly `1e-7`.
  Generated KiCad text uses ASCII `u` for micro, which KiCad's SPICE simulator also reads.
  The editor is pre-filled with a full-precision string, so saving never rounds a value.
- **Templates.** `{param}` prints the value with its unit and `{param:bare}` without it.
  Empty placeholders vanish, together with any literal glued to them (`{positions}P`).
- **Keywords.** Generated keywords include the manufacturer, MPN, package, and every value
  with and without its unit, because KiCad's chooser does not search custom fields.
- **Checks.** Each part is checked for:
  - required parameters (respecting `only_if`) and enum values;
  - values stored as text (with the correct number suggested);
  - unknown parameters (with an alias or near-miss suggestion);
  - a missing or broken symbol or footprint link;
  - symbol pins without a matching footprint pad;
  - a duplicate MPN or id;
  - a file whose name or folder doesn't match its MPN or type.

  Errors block saving and keep the part out of KiCad.
- **Atomic usage.** Symbols and footprints carry `used_by` counts; 0 means orphan. Deleting
  an atomic that a part uses is refused.

### KiCad integration

**HTTP library server (decision, verified in M0).** The app serves the KiCad HTTP library
API on localhost and provides a `.kicad_httplib` file to add to KiCad's symbol library table
(KiCad stores it as `(type "HTTP")`). KiCad requests `{root_url}/v1/`, `categories.json`, and
`parts/category/{id}.json`. It sends `Authorization: Token <token>` and a `KiCad/10.0.x`
user agent. It never calls `parts/{id}.json` when the category list includes `fields`.

- **The category list must carry the full part record**: `symbolIdStr`, the exclude flags,
  and every field. KiCad builds parts from the list alone, so a list entry without
  `symbolIdStr` becomes a part with fields but no symbol graphics.
- Categories map to part types and each one appears as its own chooser library named
  `<nickname> - <category name>`.
- Part `name` is the chooser entry, and **it is the link key**: a placed part is recorded as
  `lib_id "<httplib nickname>:<part name>"`. Renaming a part breaks every placed instance
  ("symbol not found" on Update Symbols from Library). So part names must be stable (use the
  MPN), and a rename has to rewrite `lib_id` in schematics or be refused.
- Chooser search matches name, description, and keywords **but not custom field values**
  (searching a manufacturer name found nothing). Put the manufacturer and key parameters into
  `description` or `keywords`.
- Fields are name/value/visible triples. All of them show in the chooser's details pane;
  the `visible` flag is respected on the canvas; all of them are written into the schematic.
- `symbolIdStr` and the footprint field resolve against **hidden** libraries, including
  children of a hidden nested `Table` entry, which are addressed by the child's own nickname.
- The schematic embeds a full copy of each placed part (symbol graphics and fields in
  `lib_symbols`), so placed parts keep rendering when the server is down.
- Caching (KiCad 10.0.8):
  - `categories.json` is fetched only when the library loads, effectively at KiCad startup.
    **A new category needs a full KiCad restart**; reopening Eeschema was not enough.
  - Part lists are re-polled in the background every `timeout_categories_seconds` (observed
    exactly 90 s and 45 s), so new and edited parts appear in the chooser within one poll.
    `timeout_parts_seconds` had no observable effect.
  - Edits reach already placed parts only through Tools → Update Symbols from Library.
- Server down or erroring (KiCad 10.0.8):
  - Server unreachable at startup: the library is silently missing from the chooser. The
    only sign is a warning icon in Manage Symbol Libraries ("Could not connect to server").
  - Server comes back: KiCad does not retry until the schematic editor is closed and
    reopened.
  - **A non-200 response to a part-list poll after a successful load made KiCad crash** the
    next time the chooser opened. The server must never return errors on list endpoints;
    serve the last good data instead. It should be running before KiCad starts (reconsider
    start-at-login defaulting to on). Worth reporting upstream.

**Hiding atomics (verified in M0).** The `(hidden)` flag hides a library from the symbol
chooser but **not** from the Symbol Editor or Footprint Editor, which list hidden libraries
normally. A hidden flag on a nested `Table` entry also hides every library in that table from
the chooser. That gives the simplest setup:

- One global entry per table type, named `KiCatalog_Libraries`, of `(type "Table")`,
  pointing to `${KICATALOG}/sym-lib-table` (or `fp-lib-table`) in the library repo. The
  symbol entry is `(hidden)`; the footprint entry stays visible, so footprints such as
  mounting holes can still be placed on a board directly. The app owns the repo table files
  and only touches the user's global tables to add these entries.
- `${KICATALOG}` is defined in KiCad's path settings (`kicad_common.json`,
  `environment.vars`).
- The entries must not be `(disabled)`: a disabled table is not loaded, so parts could not
  resolve their symbols. The earlier `KiCatalog` entries on this machine are disabled; the
  setup replaces them.
- The HTTP parts library is a third global entry, nicknamed `KiCatalog` by default.
  Placed parts are recorded as `KiCatalog:<MPN>`, so the nickname must never change after
  first use.
- A separate maintenance project is **not needed** for editing, because hidden libraries
  are already editable from any project. A project-level table also **cannot** override a
  global entry with the same nickname: the global one wins, with no warning. A maintenance
  project could still act as a launch target, but it is optional.
- Saving Manage Symbol Libraries in KiCad 10.0.8 kept the `(hidden)` flags. The app may
  still write the table files directly.
- Hiding is not a hard lock. Placement lint: a managed part has a `lib_id` of
  `<httplib nickname>:<name>` and carries a `KiCatalog_ID` field. Any placed symbol whose
  `lib_id` nickname is an atomic library is a violation.

**Previews (verified in M0).** `kicad-cli sym export svg` works on a `.kicad_symdir` folder,
on a single file inside one, or on a `.kicad_sym` library. `kicad-cli fp export svg` works on
a `.pretty` folder. Both need the output directory to exist already, or they fail with
"Failed to create file".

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

**UI style** (revised 2026-12-11). In the spirit of KiCad's own UI: a sidebar of views, a
tree or list on the left, preview in the middle, properties on the right. Comfortable
padding and full labels are fine; the rule is **don't show what the user doesn't need at a
glance** (port, paths, tokens). Those live in the KiCad view and in Settings. The status
bar shows only things that need attention, in plain words ("Connected to KiCad", "KiCad
needs a restart", "3 changes not committed").
- Right-click context menus on most things.
- A native menu bar (File, Edit, View, Library, Part, KiCad, Git, Help) with real content
  and shortcuts.
- A command palette (Ctrl+K) as an experiment.

  Menus, context menus and the palette all read one command registry.

**Standalone desktop app required.** The end product is an installed desktop application,
not a website opened in a browser. A browser tab is acceptable only as a development
convenience.

**Stack (decision, 2026-12-10): Tauri 2 shell, Rust backend, plain Svelte 5 + Vite UI.**

Why:
- It suits an always-on tray app: a small single binary with low idle memory, and official
  plugins for tray, single instance, and start at login.
- The backend is modest and I/O-bound, and the S-expression codec had to be custom anyway,
  because `kiutils` turned out lossy.
- The core library doubles as a headless CLI.

Rejected:
- Electron: idle memory and install size for a background process.
- Tauri with a sidecar: two runtimes to package per platform.

Development is backend plus a browser tab with hot reload first; the desktop shell comes
after that. System webviews differ between Windows, macOS, and Linux, so keep the UI to
plain SVG and standard web features.

### Code layout and development

```
crates/kicad-sexpr        lossless S-expression reader/writer (no KiCad semantics)
crates/kicatalog-core     repo layout, indexer, health checks, file operations, stock
                          import, kicad-cli previews, git; synchronous and headless
crates/kicatalog-server   axum API on 127.0.0.1: GUI endpoints under /api, KiCad HTTP
                          library under /kicad/v1; settings file in the platform config dir
crates/kicatalog-cli      `kicatalog` binary: serve | init | check | kicad
ui/                       Svelte 5 + Vite; talks only to /api
```

- Run it:
  - `cargo run -p kicatalog-cli -- serve --library <repo> [--ui ui/dist]`, on default port
    7766. The library path is remembered in `<config dir>/kicatalog/settings.json`.
  - UI with hot reload: `npm run dev` in `ui/` (port 5173, proxies `/api` to 7766).
  - Bootstrap a library: `kicatalog init <path> --git`.
- Tests:
  - `cargo test` runs the codec unit tests, fixture round-trips, and end-to-end operation
    tests against a fake stock folder, with no KiCad needed.
  - `cargo test --release -p kicad-sexpr -- --ignored` round-trips every file of the
    installed KiCad: 38,941 of 38,942 byte-identical. The one failure is a malformed demo
    footprint shipped by KiCad.
  - `npm run check` in `ui/` type-checks the UI.
- Fixtures in `crates/kicad-sexpr/tests/fixtures` are byte-exact copies, so
  `.gitattributes` marks them `-text`.
- The codec keeps each node's preceding whitespace and each atom's raw text. Unmodified
  files are written back byte-identical, including CRLF, and edits change only the touched
  nodes. New nodes are laid out like KiCad 10, which a test checks against a real property
  block.
- Operations (`POST /api/ops`) run one at a time, in this order:
  1. Refuse while a git merge, rebase, or conflict is present.
  2. Capture outside changes to library paths (edits made in KiCad): `git hash-object -w`
     stores each changed file's current content as a blob, but nothing is committed.
  3. Rebuild the index.
  4. Run the operation.
  5. Commit only the touched paths, with a descriptive message (batch operations add one
     line per item to the message body). Outside changes stay uncommitted, for the user
     to commit or discard. **Exception:** if the operation changed a file that also had
     outside changes, those changes are committed first, alone and exactly as captured
     ("Record outside changes to …"). That commit is built on a temporary index
     (`GIT_INDEX_FILE`, `commit-tree`, `update-ref`), so the user's staging area is
     untouched; it skips commit hooks. The app's own commit then holds only its edit.
     (Decision, 2026-12-11: replaces committing all outside changes before every
     operation.)
- **3D models are bound to their footprint** (decision, 2026-12-11), standing in for
  embedding: a footprint `footprints/<Lib>.pretty/<Name>.kicad_mod` uses
  `models/<Lib>.3dshapes/<Name>.<ext>`, referenced as `${KICATALOG}/models/...`. A second
  model with the same extension becomes `<Name>_2.<ext>`. The models folder therefore
  mirrors the footprints folder:
  - Import copies the stock model to the bound name. Copying a footprint gives the copy its
    own model files.
  - Renaming or moving a footprint moves its models. Deleting a footprint deletes them.
    Renaming a footprint library moves its `.3dshapes` folder.
  - A model file is only deleted when no footprint references it any more.
  - Health checks: `model_unbound` (wrong place, for example after a rename in KiCad) and
    `model_outside_repo`, both fixed by "Bind models". `orphan_model` (a file no footprint
    uses) is only reported, never deleted automatically.
- **Symbol names contain no whitespace** (decision, 2026-12-11; may become part of the
  conventions editor in `docs/future-features.md`). Rename, copy and import replace
  whitespace with underscores (`fsutil::normalize_symbol_name`); import also fixes the
  `extends` links. Existing names with spaces get a `symbol_name_spaces` warning, fixed by
  "Replace spaces". Footprint names are unchanged.
- Batch import (`import_items` op) imports several stock items into one library as a single
  commit. Items that cannot be imported, such as a name clash, are skipped with a warning.
  The operation fails only if nothing could be imported.
- Previews: `kicad-cli` renders into a temporary symdir or `.pretty`, and the result is
  cached in the platform cache dir, keyed by a hash of the content and the KiCad version.
  About 0.3 s uncached, a few ms cached.

**Tray / background process (required).** KiCad only sees the parts while the server is
running, so the app must keep running after its window is closed:

- Run as a tray (Windows notification area, macOS menu bar, Linux system tray) process.
  Closing the window hides it; quitting is an explicit tray menu action.
- Tray menu: open the window, New part…, status in plain words, open KiCad, commit, push
  and pull, quit. A global hotkey for New part is optional and off by default.
- Start at login on each platform, **on by default** (decision, 2026-12-11), because KiCad
  only loads the HTTP library at startup. It can be turned off in settings.
- The UI must stay a plain client of `/api` that also runs in a browser tab. Anything
  Tauri-specific goes behind a small adapter with browser fallbacks, so the shell doesn't
  lock the UI in.
- Single instance: starting a second copy focuses the existing one.
- Fixed, configurable localhost port, bound to 127.0.0.1 only, so the `.kicad_httplib`
  file stays valid across restarts.
- If the server is down, KiCad degrades quietly but does not recover on its own, and an
  error response can crash it (see KiCad integration). Surface server problems in the tray
  and never return non-200 responses to KiCad.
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
- Import symbols or footprints from KiCad's stock libraries (one or many at a time), along
  with their 3D models and corrected paths.
- Health checks: missing models, duplicate names, broken references in either direction.
- **Distributor lookup is the main way to create a part** (decision, 2026-12-11; about 90%
  of new parts come from a distributor page). New part takes an MPN or a distributor URL
  and fills in manufacturer, description, datasheet, package and parameters through the
  alias map.
  - **Digi-Key first** (Product Information API v4, OAuth2 client credentials); Mouser
    later. No credentials exist yet, so the app guides the user through setting them up.
  - Credentials live in the OS credential store, never in the repo or `settings.json`.
  - Check each service's terms before caching data.
- **Import of downloaded, already vetted files** (`.kicad_sym`, `.kicad_symdir`,
  `.kicad_mod`, `.pretty`, `.step`/`.wrl`, and zips of these). Imports are normalised
  (names, ids, bound models) and go through the same checks as stock imports. No
  integration with external symbol providers (SnapEDA and the like), by choice.
- **Stock libraries without a local install** (planned). Use the installed KiCad libraries
  when present. Otherwise download a snapshot of KiCad's GitLab repos (`kicad-symbols`,
  `kicad-footprints`, tagged per release) into the cache, and fetch 3D models one at a
  time from `kicad-packages3D`. That repo is far too large to download whole: the
  installed `3dmodels` folder alone is 3.2 GB.
- **Part lifecycle** (planned):
  - `draft`, `released` or `obsolete`, and every state can be placed;
  - the schematic check warns about draft, obsolete and out-of-date parts;
  - a released part changes only through Revise, which raises its revision number and
    asks for a note.
- **Grouped categories** (planned). A part type can have a path such as `IC/Logic`. The app
  shows it as folders, and KiCad gets the flat name "IC - Logic".
- **Generic parts are postponed** (2026-12-11; the inventory system handles them). Keep
  "part name" (the KiCad chooser entry and `lib_id` key) separate from "MPN" in code, so
  they can come back without changing the file format. BOM export happens from KiCad.
- **Curation** (planned, see `docs/plan.md`):
  - conventions with rule levels (off, note, warning, error);
  - a Relaxed or Strict profile;
  - KLC as the first preset;
  - waivers stored in the repo and manageable from the Health view;
  - generators (such as an E-series generator) produce parameter sets only, and names and
    text always come from the same template and convention pipeline.

Drawing symbols and footprints stays in KiCad's own editors.

### Git

- The app calls the `git` command and relies on the machine's existing credentials, so
  private repos work without the app handling passwords.
- **Review, never auto-commit** (decision, 2026-12-11; replaces committing each operation,
  **not implemented yet**: today's code still commits after each operation, as described
  under Operations).
  - Operations only write files. Every change, including edits made in KiCad, stays
    pending until the user commits it from the Changes view. Pending changes are grouped
    by item (symbol, footprint, model, part, registry), and each commit has a message.
  - Commit is local and works offline; Push is a separate, explicit action. Pushing is
    never automatic.
  - Undo uses a journal of pre-operation file contents (`git hash-object -w` blobs) instead
    of commits.
  - Once this lands, the outside-change recording described under Operations (temporary
    index, "Record outside changes" commit) is removed.
- It shows status (clean, dirty, ahead, behind), fetches in the background to show changes
  from others, and refuses to edit during a merge or with conflicts.
- Branching, merging, and review stay with external tools (GitHub Desktop, CLI). The app
  works on whatever branch is checked out.
- **Multi-user, many devices, many projects** (requirement, 2026-12-11).
  - Each person clones the library repo and runs their own app, which serves their clone to
    their own KiCad.
  - Everything shared lives in the repo; only machine paths live in settings.
  - Library paths in tables use `${KICATALOG}`. One file per symbol and per part keeps
    conflicts rare.
  - The HTTP nickname is shared: it is part of every placed `lib_id`, so it moves from
    machine settings into the repo (planned: `registry/library.toml`).
- **One library at a time** (decision, 2026-12-11), like GitHub Desktop. The app can know
  several library repos but works in exactly one.
  - Switching rewrites `KICATALOG` and needs KiCad to be closed.
  - Schematics placed from another library keep rendering from their embedded copies, but
    show as unknown parts until that library is active again.
- **3D models use Git LFS from the start** (decision, 2026-12-11). Adding LFS later means
  rewriting history in every clone. `init` should write the `.gitattributes` for
  `models/**`, and the health check should verify `git lfs`. Not implemented yet.
- Never modify a library file that is open in KiCad; warn instead. Always have a git commit
  or backup before the app rewrites KiCad files.

## Known facts and open questions

Milestone 0 was run on 2026-12-10 with KiCad 10.0.8 (the latest stable release; 10.0.9 was
at RC1) on Windows 11. The spike scripts were throwaway and are not kept. Findings:

- **Environment.** KiCad config and library tables live in `%APPDATA%\kicad\10.0\` on
  Windows. Per KiCad's documentation they are in `~/Library/Preferences/kicad/10.0/` on
  macOS and `~/.config/kicad/10.0/` on Linux; both are unverified on this machine. KiCad 9.0
  and a 10.99 nightly are also installed, each with its own config folder, so tests must use
  the 10.0 binaries. KiCad's own table files use CRLF line endings on Windows.
- **HTTP library**: refresh, caching, field display, search, `lib_id` format, and outage
  behavior are all documented under KiCad integration. Summary:
  - New parts appear without a reload; new categories need a KiCad restart.
  - Custom fields show in the chooser but are not searchable.
  - Part names are link keys.
  - An error response can crash KiCad 10.0.8.
- **Hidden libraries.**
  - Hidden libraries are excluded from the chooser, and so are children of a hidden `Table`
    entry.
  - They are still listed and editable in the Symbol and Footprint Editors. The earlier note
    saying they disappear from the Symbol Editor did not reproduce; it may have come from
    the `(disabled)` flag.
  - Parts can reference symbols and footprints in hidden libraries.
  - A project-level entry does **not** override a global entry with the same nickname: the
    global one wins, silently. The maintenance-project approach is therefore unnecessary,
    and it would not work as designed anyway.
- **Editor launch (Windows).**
  - `kicad.exe <project.kicad_pro>` opens the project manager.
  - `kicad.exe --frame fpedit` opens a standalone Footprint Editor, and
    `kicad.exe --frame fpedit <file.kicad_mod>` loads that footprint. It loads as an unsaved
    copy, not tied to its library.
  - The frames `kicad.exe` accepts are `pcb, fpedit, sch, calc, bm2cmp, ds, gerb`. There is
    **no symbol editor frame**.
  - `--frame sch` exits immediately.
  - Passing a `.kicad_sym` file to `eeschema.exe` or `kicad.exe` gives an error.
  - `pcbnew.exe <.kicad_mod>` and `--frame fpedit <.pretty>` give an error.
  - No KiCad file associations are registered on this machine.
  - Opening a specific symbol from outside is still impossible. Fallback: launch KiCad or the
    current project, and copy the symbol name to the clipboard for the Symbol Editor's filter
    box.
  - IPC API in 10.0.8, read from KiCad's source on 2026-12-11 (corrects the earlier
    notes taken from DLL strings; details in `docs/kicad-integration.md`):
    - There is no open-library-item command.
    - Eeschema registers only `GetOpenDocuments` plus generic item editing. **`RunAction`
      exists only in the PCB editor.**
    - `common.Control.showSymbolEditor` and `showFootprintEditor` only open or raise an
      editor, never on a specific item. Through the API they probably misfire: RunAction
      passes `true` as the action parameter, which replaces the editor type.
    - Not confirmed at runtime. The API server is off by default
      (`api.enable_server` in `kicad_common.json`).
    - So "Edit in KiCad" stays the fallback: launch or raise KiCad, and copy the name to
      the clipboard.
  - **Clipboard placement looks possible.** Eeschema's paste accepts plain S-expression
    text and keeps each symbol's `lib_id`, taking the graphics from the clipboard's own
    `lib_symbols`. A generated snippet could therefore place a linked `KiCatalog:<MPN>`
    part. Needs a runtime check.
- **File formats.**
  - `kiutils` 1.4.8 is **lossy on KiCad 10 files** and must not be used for writing.
    Re-saving changed all 87 test files: it drops `exclude_from_sim`, `in_pos_files`,
    `duplicate_pin_numbers_are_jumpers`, `do_not_autoplace` and `generator_version`, adds
    `tedit`, and strips `(hidden)` from library tables.
  - A ~100-line custom S-expression reader and writer kept every token on all 87 files
    (symdir, `.kicad_sym`, footprints, schematics, lib tables). It was byte-identical on all
    41 KiCad-saved symdir files. Remaining byte differences only came from files written by
    other tools (the footprint generator, KiCad 9.99, the lib-table writer).
  - Decision: write a custom codec that keeps the original source text of untouched nodes
    and only re-emits the nodes it edits. That guarantees minimal diffs and preserves line
    endings.
  - `kicad-cli sym upgrade --force -o <name>.kicad_symdir/ <lib>.kicad_sym` **does**
    produce a symdir, but only with the trailing slash; without it, it writes a single file
    with that name. This corrects the earlier note; verified 2026-12-11. The app still does
    the split itself.
  - The stock `.kicad_sym` and `.kicad_symdir` shipped with 10.0.8 are not the same
    revision: 17 of 537 `Device` symbols differ. KiCatalog imports from the symdir, while
    KiCad's stock table uses the `.kicad_sym`.
- **New lead: Remote Symbols panel.** KiCad 10.0.6+ adds View → Panels → Remote Symbols to
  Eeschema.
  - The panel is an embedded web view showing a provider's `panel_url`. The page talks to
    KiCad through a JavaScript bridge (`window.kiclient.postMessage`) using JSON RPC
    messages, for example `PLACE_COMPONENT` according to a third-party provider's docs.
  - Providers are configured by metadata URL. Their schemas are in
    `share/kicad/schemas/kicad-remote-*.schema.json` and allow
    `allow_insecure_localhost`, with auth either none or OAuth2.
  - Picking a part downloads its assets: symbol, footprint, 3D model, SPICE. They are
    checked against size, content type and sha256, then written into local libraries:
    `remote_symbols.destination_dir` (default `${KIPRJMOD}/RemoteLibrary`) with a
    `library_prefix` and optional `add_to_global_table`. The symbol can then be placed.
  - Known limit: 10.0.x places only the first unit of a multi-unit symbol.
  - Potential: a parametric part search inside Eeschema, served by this app on localhost.
  - Problem: placement works by copying the part into another library, so placed parts
    would not link to the HTTP library.
  - Source check (2026-12-11): every placement saves into a local
    `<prefix>_<library>.kicad_sym` first, so the panel **cannot place linked KiCatalog
    parts**. It is only worth revisiting as a search page combined with clipboard
    placement.
- Open: whether a SQLite index is needed at all. Decide once library size is known.
- **Symbol Editor save into a symdir** (Milestone 1, KiCad 10.0.8):
  - KiCad's "Add Library" file picker only accepts `.kicad_sym` files, so a symdir has to
    be registered by writing the library table (the app does this).
  - Saving one symbol **rewrites every symbol file in that library**. It keeps one file per
    symbol and reformats nothing, but it puts user fields before KiCad's internal `ki_*`
    properties.
  - So KiCatalog inserts new symbol properties before the first `ki_*` property. A test
    checks this byte for byte against a file KiCad saved
    (`crates/kicatalog-core/tests/fixtures`). With that, a KiCad save changes only the
    symbol that was edited, and our `KiCatalog_UID` survives it.
- **Footprint Editor save** (Milestone 1, KiCad 10.0.8):
  - Saving one footprint rewrites only that `.kicad_mod`, and user properties stay in file
    order. Appending `KiCatalog_UID` after the last property is therefore stable.
  - KiCad adds a `(uuid …)` to every footprint item, including properties, so our property
    is written with its own uuid.
  - Stock footprints come from KiCad's generator script, so the first KiCad save also
    renames the generator to `pcbnew`, adds `generator_version` and uuids, and adds the
    `Datasheet` and `Description` fields.
  - `kicad-cli fp upgrade --force` produces exactly the Footprint Editor's output. Footprint
    import therefore runs it first: that cleanup lands in the import commit, and a later
    KiCad save shows only real edits. A test checks that re-saving an imported footprint
    is a no-op.
  - Footprints imported without `kicad-cli` (or before this change) still get that
    one-time cleanup on their first KiCad save.
- Open: does a footprint from a hidden library get assigned correctly on the PCB through
  Update PCB from Schematic? Only the chooser preview was checked.
- Open: backend language (Rust, TypeScript, or Python) and whether Tauri is the right shell.
  The UI-as-client-of-a-localhost-API structure is the part to keep.
- Open: tray support quality per platform, especially Linux desktop environments.

## Milestones

0. **Spikes.** Done 2026-12-10; findings are in the section above.
1. Library indexer, lossless S-expression codec, file manager, and previews. Implemented
   2026-12-10. Not done yet:
   - "Used by" counts and orphan detection, which need parts (Milestone 2).
   - Warning when saved schematics use an item, which needs the schematic scan
     (Milestone 3).
   - A file watcher; today a manual Rescan, or the next operation, picks up KiCad edits.
   - Detecting a library file that is open in KiCad.
   - The Tauri desktop shell and tray.
2. Parameter registry, part editor, and HTTP server backed by real data. Implemented
   2026-12-10:
   - KiCad endpoints are under `/kicad/v1/`.
   - The `.kicad_httplib` file is served at `/api/kicad/httplib`. Its root URL is
     `http://127.0.0.1:<port>/kicad`, with a 30 s poll.
   - Every part record carries a hidden `KiCatalog_Part` field holding the part id, for
     the placement lint.
   - Not yet checked against a running KiCad: the records follow everything observed in
     Milestone 0, but the first real use should confirm that the chooser and field
     display look right.
3. Library table management (the hidden `KiCatalog_Libraries` Table entry plus the repo
   tables), placement lint, and handling of part renames in schematics. Implemented
   2026-12-10:
   - **KiCad setup** (UI: KiCad… → KiCad setup; CLI: `kicatalog kicad-setup [--apply]`).
     It checks, and on request writes:
     - the `KICATALOG` path variable;
     - the two `KiCatalog_Libraries` Table entries;
     - the `KiCatalog` HTTP entry;
     - `<config dir>/kicatalog/kicatalog.kicad_httplib`.

     It removes duplicate or squatting entries and refuses while any KiCad process runs,
     because KiCad rewrites `kicad_common.json` on exit. Every changed KiCad file is
     backed up to `<local data dir>/kicatalog/backups/<time>-kicad-config/` first.
     `kicad_common.json` is rewritten with key order and number text preserved; on this
     machine the round trip is byte-identical.
   - **Schematic check** (UI: KiCad… → Projects; CLI: `kicatalog lint <project>`). It reads
     every `.kicad_sch` losslessly and classifies each placed symbol as one of:
     - managed (up to date);
     - out of date, with the differing fields listed;
     - renamed (placed under an old MPN; fixable);
     - unknown part (deleted from the library);
     - atomic placed directly;
     - not a KiCatalog part (power symbols and flags are ignored).

     Parts are recognised by the hidden `KiCatalog_Part` field, falling back to the
     nickname and MPN.
   - **Relink.** It rewrites the instance `lib_id`, the cached symbol's name and its unit
     sub-symbol names, and nothing else (a test checks this on a KiCad-saved schematic).
     It refuses while KiCad has the project open (`~*.lck` files) and backs up each file
     first. Afterwards, Tools → Update Symbols from Library in KiCad refreshes the fields.
   - **Known projects** live in the app settings. Each part shows which projects and
     references use it.
   - Applied to the laptop's KiCad config on 2026-12-11, with the library repo at
     `../kicatalog-library`. Not yet done: a first real place-and-update round trip in
     KiCad, and warning about schematic usage before deleting an atomic.
Feedback round 1 (2026-12-11): symbol names without spaces, batch import, 3D models bound
to footprints, and no automatic commits of outside changes (all described above).
Candidate features for later are collected in `docs/future-features.md`.

Workflow plan (2026-12-11): the roadmap from here is in `docs/plan.md`:
- A: KiCad integration investigation;
- B: git review mode;
- C: Tauri shell and UI restructure;
- D: new-part speed, lifecycle;
- E: KiCad integration features;
- F: curation;
- G: stock snapshots and history.

Findings from the KiCad investigation are in `docs/kicad-integration.md`.

Phase A status (2026-12-11):
- Done: source investigation, the `kicad-cli` check, and stock-from-GitLab verification.
- Done: KiCad endpoints that never error (panic guard with last good data,
  poison-tolerant index lock).
- Done: request telemetry (`GET /api/kicad/connection`, shown in KiCad… → Connection).
  Only `KiCad/` user agents count towards the state.
- Waiting on a KiCad session (checklist in `docs/kicad-integration.md`): clipboard
  placement, re-reading categories, and runtime IPC behavior.

## Working conventions

- Prefer small, testable pieces. Write tests for parsers and writers using real library files.
- Treat KiCad file formats as external: round-trip them without loss, and diff before and
  after writes.
- Keep API keys and machine-specific paths out of the repo.
- Everything must work on Windows, macOS, and Linux: no platform-specific assumptions in
  paths, line endings, process launching, or shell commands.
- If a decision in this document turns out wrong or a better framework or approach appears,
  change course and update this file.