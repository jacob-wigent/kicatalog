# KiCatalog: current features (as of Milestone 3)

A quick tour of what exists today and where it lives. Not the real docs.

## The big picture

```
KiCad ──HTTP (/kicad/v1)──┐
                          ├── kicatalog server (127.0.0.1:7766) ── reads/writes ── library repo (git)
Browser UI ──/api─────────┘                         │
                                                    └── runs kicad-cli (previews), git
```

- **Software repo** (this one): Rust backend + Svelte UI.
- **Library repo** (`kicatalog-library`): the data. Plain text files under git.
- **KiCad** sees two things: the atomic libraries (through a hidden table) and the
  parts (through the HTTP library).

## The library repo

| Folder / file | Contents |
|---|---|
| `symbols/*.kicad_symdir/` | Atomic symbols, one `.kicad_sym` file per symbol |
| `footprints/*.pretty/` | Atomic footprints |
| `models/<fp lib>.3dshapes/` | 3D models, bound to their footprint: `<footprint name>.<ext>` |
| `parts/<type>/<MPN>.toml` | One file per part |
| `registry/*.toml` | Parameter definitions, part types, KiCad export mapping, aliases |
| `sym-lib-table`, `fp-lib-table` | Lists the atomic libraries; KiCad loads these via `${KICATALOG}` |

Every atomic symbol and footprint carries a hidden `KiCatalog_UID` property. Parts link to
atomics by that id, not by name, so renaming or moving an atomic (even inside KiCad)
does not break parts.

## Features

### 1. Atomic library manager ("Symbols & footprints" tab)
- Tree of libraries → items, with an SVG preview and properties panel.
- Create, rename, and delete libraries; rename, copy, move, and delete items. Renames also fix
  up what points at the item (derived symbols, symbols' default footprint).
- Symbol names never contain spaces: they become underscores.
- **3D models are bound to their footprint**, as if embedded. A footprint `Lib:Name` uses
  `models/Lib.3dshapes/Name.step`. Renaming, moving, copying, or deleting the footprint
  does the same to its model.
- **Import from KiCad…**: search the stock KiCad libraries and import one or many items in
  one go (Ctrl/Shift-click), as a single commit. Parent symbols come along, 3D models are
  copied in under the footprint's name, and footprints are normalised with
  `kicad-cli fp upgrade` so your first KiCad save shows only your edit.
- "Used by" counts per atomic; an atomic used by a part cannot be deleted.
- **Problems** panel: health checks, many with a one-click fix. They cover:
  - missing or duplicate ids, and broken `extends`;
  - a library table out of sync;
  - 3D models that are missing, outside the repo, not named after their footprint, or orphaned;
  - symbol names with spaces.

### 2. Parts ("Parts" tab)
- Parts grouped by type (resistor, capacitor, inductor, diode, connector), in a sortable table.
- Part editor: MPN, manufacturer, datasheet, pick a symbol and footprint (with previews),
  then fill the parameters the type's template asks for. Required fields and allowed values
  are enforced; errors block saving.
- Values are typed naturally (`10k`, `4k7`, `100nF`) and stored in base units
  (`resistance = 10000.0 # 10kΩ`).
- Value, description, and keywords are generated from templates in `part-types.toml`.
- Checks per part: missing params, bad values, unknown params (with alias suggestions),
  broken symbol or footprint links, symbol pins without matching pads, and duplicate MPNs.

### 3. KiCad HTTP library
- The server answers KiCad's HTTP library API at `/kicad/v1/`. Each part type is a
  category; each part appears as `KiCatalog:<MPN>` in the symbol chooser.
- Every list entry is the full record (symbol, footprint, all fields), because KiCad never
  asks for single parts. Fields come from `kicad-export.toml`. A hidden `KiCatalog_Part`
  field carries the part id.
- These endpoints **never return an error status**, because KiCad 10.0.8 can crash on one.
  Parts with errors are just left out. If building a response fails, the last good response
  is served instead.
- **Connection** ("KiCad…" → Connection) logs every request KiCad makes and turns it into a
  plain-language state: connected, needs a restart (categories changed since KiCad loaded
  them), wrong token, not loaded yet, idle, or not running.

### 4. KiCad setup ("KiCad…" → KiCad setup, or `kicatalog kicad-setup [--apply]`)
Checks and writes KiCad's global config:
- `KICATALOG` path variable → library repo.
- `KiCatalog_Libraries` Table entries in the global symbol table (hidden) and footprint
  table (visible).
- `KiCatalog` HTTP entry plus the generated `.kicad_httplib` file.

It refuses while KiCad is running and backs up every file first.

### 5. Schematic check and relink ("KiCad…" → Projects, or `kicatalog lint <project>`)
- Reads a project's schematics and classifies each placed symbol: up to date, out of
  date, placed under an old MPN (renamed), deleted part, atomic placed directly, or not a
  KiCatalog part.
- **Relink** fixes renamed parts by rewriting `lib_id`s in the schematic (backed up first,
  refused while the project is open). Then run Tools → Update Symbols from Library in KiCad.
- Known projects are remembered, so each part can show where it is used.

### 6. Git, automatically
Each change made in the app runs these steps in order (`POST /api/ops`):
1. Refuse if a merge or rebase is in progress.
2. Note any edits made outside the app (in KiCad). They are saved as git blobs but **not
   committed**.
3. Re-scan the repo.
4. Make the change.
5. Commit only the files it touched.

Your KiCad edits stay uncommitted for you to deal with. The one exception: if the app
changes a file you also edited in KiCad, your edit is committed first in its own
"Record outside changes" commit, so the app's commit contains only its own change.

Pushing and pulling are up to you.

## How it's built

| Crate / folder | Role |
|---|---|
| `crates/kicad-sexpr` | Lossless KiCad file reader/writer. Untouched files are written back byte-identical; edits change only the touched nodes. |
| `crates/kicatalog-core` | All the logic, synchronous and headless. Key modules: `index` (scan + health checks), `ops` (every change), `parts`, `registry`, `units`, `kicad_http`, `kicad_config`, `schematic`, `stock`, `preview`, `git`. |
| `crates/kicatalog-server` | axum HTTP server: `/api/*` for the UI, `/kicad/v1/*` for KiCad. |
| `crates/kicatalog-cli` | The `kicatalog` binary: `serve`, `init`, `check`, `kicad`, `kicad-setup`, `lint`. |
| `ui/` | Svelte 5 + Vite. `App.svelte` (shell + library view), `PartsView`, `KicadPanel`, `ImportDialog`, `ItemPicker`. |

Data flow: the server keeps an in-memory **index** rebuilt from disk (on start, Rescan,
and before and after every operation). There is no database. Previews are rendered by
`kicad-cli` and cached in the platform cache folder.

## Running it

```
cargo run --release -p kicatalog-cli -- serve --ui ui/dist   # http://127.0.0.1:7766
cd ui && npm run dev                                          # UI hot reload on :5173
cargo test                                                    # backend tests
```

Start the server **before** KiCad, or the parts library will silently be missing until
KiCad restarts.

## Not done yet
(See also [future-features.md](future-features.md).)
- Desktop shell and tray (Tauri), start at login.
- File watcher (use Rescan after editing in KiCad).
- A first real round trip in KiCad: place a part, edit it, then run Update Symbols from
  Library.
- Warning before deleting an atomic that schematics use.
- Distributor lookups (Milestone 4).
