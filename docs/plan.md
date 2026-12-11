# KiCatalog: workflow and interface plan

## Context

Milestones 0–3 and feedback round 1 are done. The app works, but it is still a developer
tool: run from the CLI, used in a browser tab, with features added one at a time. This plan
sets the direction for daily use. Agreed on 2026-12-11; the decisions are recorded in CLAUDE.md.

Goals: simple but powerful, seamless with KiCad, and usable by several people across many
devices and projects. Curation should be strict but customizable. Technical details stay out
of sight until something breaks.

---

## 2. Phase A, now: KiCad integration investigation

You asked to know how far the KiCad integration can go as soon as possible. This is the
first work.

**Deliverable:** `docs/kicad-integration.md`, a verified capability matrix. Each entry is
marked "works", "partly works", or "impossible in 10.0.8", with the exact steps used. Spike
scripts are throwaway, as in M0.

| # | Question | Method |
|---|---|---|
| 1 | **Open the Symbol Editor or Footprint Editor from outside**, ideally on a specific item | Enable `api.enable_server`; drive the IPC API with the `kicad-python` (kipy) package; try `RunAction` with `common.Control.showSymbolEditor` / `showFootprintEditor`; list the actions and commands the API really exposes for Eeschema in 10.0.8 |
| 2 | What else the IPC API can do from outside for **Eeschema**: read the open project or schematic, the selection, placed symbols; trigger "Update symbols from library"; refresh libraries | Same session; record each request type and its response |
| 3 | **Footprint Editor on a specific footprint**: `--frame fpedit <file>` opens an unsaved copy. Can the API then select a library item? | CLI plus API |
| 4 | **Clipboard placement** ("Copy for KiCad"): does Ctrl+V in Eeschema accept a symbol S-expression with `lib_id "KiCatalog:<name>"` and a `lib_symbols` entry, so the result is a properly linked HTTP part? | Copy a placed part in KiCad, inspect the clipboard text, then synthesize one and paste it |
| 5 | **Make KiCad reload libraries** without a restart (new categories need a restart today) | API actions, or closing and reopening Eeschema through the API |
| 6 | **Recent projects list** for auto-discovering projects | Find it in KiCad 10's config (`kicad.json`?) |
| 7 | **Remote Symbols panel** served locally by KiCatalog. This is your own server, not an external provider. Can it place an HTTP-linked part, or only copy into another library? | Read `panel_remote_symbol.cpp` for the full RPC set, then a tiny localhost panel |
| 8 | **Running state**: which project is open (`~*.lck`), and whether a library file is open in an editor | File and process checks, and the API |
| 9 | `kicad-cli sym upgrade` to a symdir (the CLAUDE.md correction above) | One command |

Already answered while planning: **#6.** KiCad 10 keeps recent projects in
`%APPDATA%\kicad\10.0\kicad.json` under `file_history`, as a list of `.kicad_pro` paths. That
is enough for project auto-discovery.

**Who does what.** I can do most of it alone, but not all:
- **I can do these unattended:**
  - read KiCad's source (`panel_remote_symbol.cpp`, the API `.proto` definitions, the
    paste handler);
  - run `kicad-cli` (#9);
  - back up `kicad_common.json`, then turn on `api.enable_server` (KiCad must be closed for
    that, and I restore it afterwards);
  - install `kicad-python` into a throwaway virtual environment in the scratchpad;
  - launch KiCad and send API calls, checking the result through responses, processes, and
    window titles (#1, #2, #3, #5, #8, partly).

  This opens KiCad windows on the laptop while you're away, but it doesn't touch your
  projects. Tests use `kicatalog-test`.
- **These need you at the KiCad window, about 15 minutes with a checklist I'll prepare:**
  - **#4, clipboard paste.** Pressing Ctrl+V on the canvas and clicking to place is GUI
    input I can't drive. I'll predict the result from the paste source code and prepare
    the clipboard content.
  - **#7, Remote Symbols panel.** I'll build the localhost provider; you open
    View → Panels → Remote Symbols and try placing.
  - **Visual confirmation for #1, #3, #5.** I can see that an editor window opened, but not
    reliably whether the right symbol is shown, or whether the chooser refreshed.

The rest of the roadmap is then adjusted to these results. For example, if (1) works, every
symbol and footprint gets an "Edit in KiCad" action. If it doesn't, the fallback (launch
KiCad and copy the name to the clipboard) is made as smooth as possible.

---

## 3. Launch and lifecycle

- **Tauri tray app**, with the server embedded in-process (`kicatalog-server` used as a
  library). It is single-instance and starts at login (on by default). Closing the window
  hides it; Quit is in the tray.
- **The UI is not locked in.** The Svelte app stays a pure client of `/api`, served the same
  way in the Tauri webview and in a browser tab. Nothing in the UI depends on Tauri except
  an optional `shell.ts` adapter: native menu events, open folder, notifications. Each has
  a browser fallback.
- **Tray icon**: normal, attention (health errors, setup drift, KiCad needs a restart), or
  error (server down, library missing).
- **Tray menu:**
  - Open KiCatalog;
  - New part…;
  - a status line in plain words ("Connected to KiCad", or "KiCad needs a restart");
  - Open KiCad;
  - Commit… (with the number of pending changes);
  - Push;
  - Pull;
  - Quit.
- **Global hotkey for New part**: optional, off by default.
- **First-run wizard:**
  1. Choose the library: clone from a URL, open a folder, or create a new one.
  2. Detect KiCad.
  3. Connect KiCad: show the planned changes and wait for KiCad to close.
  4. Choose the stock source (§9).
  5. Done.
- **Library switcher**, GitHub-Desktop style: File → Switch library…, and a library name
  in the title bar. Switching:
  1. asks to commit or stash pending changes;
  2. needs KiCad to be closed, because `KICATALOG` changes in `kicad_common.json`;
  3. rewrites the KiCad config.

  Schematics placed from another library keep rendering (embedded copies), but they show as
  "unknown library" in the project check until that library is active again.

---

## 4. Interface

### Layout

```
┌ File  Edit  View  Library  Part  KiCad  Git  Help ─────────── [Library: kicatalog-library ▾]┐
├──────────────┬─────────────────────────────────────────────────────────────────────────────────┤
│ Parts        │                                                                                  │
│ Library      │   view content: list or tree · preview · properties panel                        │
│ Health  (3)  │                                                                                  │
│ Changes (5)  │                                                                                  │
│ KiCad        │                                                                                  │
│ Registry     │                                                                                  │
│              ├──────────────────────────────────────────────────────────────────────────────────┤
│ Settings     │ ● Connected to KiCad      5 changes not pushed      2 warnings                    │
└──────────────┴─────────────────────────────────────────────────────────────────────────────────┘
```

- **Sidebar with full labels and counts.** Comfortable padding; still dense where it pays
  off (tables, trees).
- **Status bar: only things that need attention.**
  - A KiCad connection state in words: "Connected", "KiCad needs a restart", "KiCad hasn't
    connected", "Setup changed".
  - Unpushed or uncommitted changes.
  - Health counts.

  Port, paths, and tokens appear only in the KiCad view and in Settings.
- **Right-click context menus everywhere:**
  - tree items: Edit in KiCad, Rename, Copy to…, Move to…, Delete, Inspect, Show in folder,
    and Create part from this;
  - table rows: Duplicate, Change lifecycle, Bulk edit, Where used;
  - health rows: Fix, Waive…, Go to item;
  - change rows: View diff, Discard, Commit only this.
- **Native menu bar with real content** (each entry has a shortcut):
  - **File**: New part (Ctrl+N), Import files…, Switch library…, Settings, Quit.
  - **Edit**: Undo (Ctrl+Z, using the operation journal), Rename (F2), Duplicate (Ctrl+D),
    Delete, Find (Ctrl+F).
  - **View**: each view (Ctrl+1…6), Command palette, Refresh.
  - **Library**: New library, New symbol or footprint, Import from KiCad stock…, Bind
    models.
  - **Part**: New, Generate series…, Change lifecycle.
  - **KiCad**: Open KiCad, Edit in KiCad, Check projects, KiCad setup.
  - **Git**: Commit (Ctrl+Enter), Push, Pull, History.
  - **Help**: Documentation, Copy diagnostic report.
- **Command palette (Ctrl+K)**: an experiment to try out. It finds parts, items, and
  commands. It's cheap once the command registry exists, because the menus, context
  menus, and palette all read one registry (`ui/src/lib/commands.ts`).

### Views

| View | Contents |
|---|---|
| **Parts** (home) | Category folder tree (IC → Logic) on the left; table with column filters (unit-aware ranges); editor panel. Lifecycle badges. Bulk edit on a multi-selection |
| **Library** | Symbols, footprints, 3D models. **Source switch: "My library" or "KiCad stock"**, so importing is part of browsing. Preview, properties, used by (parts and projects), Edit in KiCad |
| **Health** | Problems grouped by rule, filters, batch fix, waivers (listed and revocable), a "why" link to each rule |
| **Changes** | Pending changes grouped by item, diff per item (visual for symbols and footprints, field diff for parts), commit message, Commit, Push, Pull, per-item history |
| **KiCad** | Connection checklist with Fix buttons, projects and schematic check, backups, and the request log behind a "Details" disclosure. Optionally later: a "What KiCad sees" preview (a KiCad record tab on each part first) |
| **Registry** | Parameters, part types and categories, templates, KiCad export mapping, aliases, conventions; live preview of the generated text |
| **Settings** | "This computer" and "This library (shared)", each clearly labeled |

---

## 5. Parts: lifecycle, categories, generators

### Lifecycle

- `lifecycle = "draft" | "released" | "obsolete"` in the part file. The default for a new
  part is draft.
- It is exported to KiCad as a hidden field, `KiCatalog_Lifecycle`.
- Every state can be placed.
- Released parts can only be edited after an explicit **Revise**, which increases
  `revision` and asks for a note that goes into the commit message.
- The **schematic check** gains three warnings, using the library's current state:
  - draft part placed;
  - obsolete part placed;
  - placed revision older than the library revision.

  "Out of date" already exists. The check runs from the KiCad view and, once watching
  exists, whenever a project changes.

### Generic parts: postponed, but kept possible

Generic parts aren't built now; your inventory system handles them. To keep the door open
cheaply:
- The code uses **"part name"** (the KiCad chooser entry and the `lib_id` key) as a concept
  separate from **"MPN"**. Today the name is always the MPN, and the part file needs no
  `name` key.
- Every function that needs the KiCad name calls one function, `PartEntry::kicad_name()`,
  never `.mpn` directly. That covers the HTTP records, relink, lint, and the generator
  naming pipeline.
- If generic parts return, they would add a `name` and a list of manufacturer choices.
  Nothing else in the file format or KiCad linkage would have to change.

### Grouped categories

- `part-types.toml` gets `category = "IC/Logic"`; the default is the type's label.
- The Parts view shows the folder tree. The KiCad category name is the path joined with
  " - ", for example "IC - Logic".
- New categories need a KiCad restart. The app detects when KiCad's category list is out of
  date (§7) and says so.

### Generators (E-series first)

- A generator produces **parameter sets only**: E-series × decade range × package ×
  tolerance × power. Each set goes through the same pipeline as a hand-made part:
  - name from the naming template or conventions;
  - footprint from the package rule;
  - Value and description from the templates;
  - the same checks.
- It shows a preview table of the parts to be created, flags conflicts (an existing name or
  MPN), and writes everything as one pending change set.
- The E-series values are generated from IEC 60063 tables. Take the values from the
  standard or from a verified copy, never from memory, and test them against known
  values.

---

## 6. New-part workflow (distributor first)

Target: an MPN or distributor URL in, a part saved in about 30 s.

1. **New part** (Ctrl+N, tray, or palette): one input field accepting an MPN, a Mouser URL,
   or a Digi-Key URL (the part number is taken from the URL).
2. **Lookup**, Digi-Key first, Mouser later:
   - Digi-Key Product Information API v4, with OAuth2 client credentials. You don't have
     credentials yet. The setup guide in Settings explains how to register an app on
     Digi-Key's developer portal and paste in the client id and secret. Check the current
     steps and terms there when implementing.
   - Credentials are kept in the OS credential store (Windows Credential Manager through
     the `keyring` crate), never in the repo or `settings.json`.
   - Fills manufacturer, MPN, description, datasheet URL, package, and parameters through
     the alias map. Unmapped names are flagged.
   - Suggests the part type from the distributor's category (an alias map for categories).
   - Check each service's terms before caching anything.
3. **Type defaults** (`part-types.toml`):
   - `default_symbol`;
   - **package → footprint rules** (0603 → `R_0603_1608Metric`).

   For passives, the symbol and footprint are filled in automatically.
4. **Pickers** search my library and KiCad stock together. A stock item is imported inline,
   through the gates.
5. The pin/pad check is shown inline; save; the part appears as draft.
6. The status shows when KiCad has fetched it (telemetry, §7).

**Importing downloaded, vetted files:** File → Import files…, or drag and drop. Accepts
`.kicad_sym`, `.kicad_symdir`, `.kicad_mod`, `.pretty`, `.step`/`.wrl`, and `.zip` files
containing these. Imported items are then normalised (names, ids, model binding) and pass
the same gates as stock imports. There are no provider APIs.

---

## 7. KiCad connection: seamless, inspectable when broken

1. **Robustness, first and cheap.** KiCad list endpoints never return non-200. The last
   good JSON is cached in `AppState`, and a failed index rebuild never serves an empty
   list. Tests cover this.
2. **Request telemetry.** A ring buffer of KiCad requests: time, path, User-Agent (KiCad
   version), whether the token was valid, and what was served. From it the app can tell:
   - KiCad is connected (polled recently);
   - **KiCad needs a restart** (the categories it fetched differ from the current ones);
   - **KiCad started before KiCatalog** (a KiCad process is running, but no
     `categories.json` request has arrived since it started);
   - the token or port is wrong.
3. **KiCad view checklist** (plain words, Fix buttons, "Show raw" behind a disclosure):
   1. KiCad install;
   2. config folder;
   3. `KICATALOG` points at this library;
   4. symbol Table entry (hidden, not disabled);
   5. footprint Table entry;
   6. HTTP entry, httplib file, and port and token match;
   7. server listening;
   8. KiCad connected;
   9. categories current;
   10. repo tables consistent;
   11. parts resolve.

   It is the same as `kicatalog doctor` on the CLI. **Copy diagnostic report** puts all of
   this on the clipboard with paths reduced to placeholders.
4. **Watchers** (`notify` crate):
   - library repo (KiCad saves appear without Rescan);
   - KiCad config files (setup drift);
   - known projects (re-check them, and notify about draft, obsolete, or out-of-date parts
     and renames).

   Server-sent events at `/api/events` replace the reload after each operation.

---

## 8. Git: review only, no automatic commits

- **Operations write files and never commit.** The Changes view groups pending changes by
  item:
  - symbol, footprint, model, part, registry;
  - outside edits from KiCad, which appear as their own items.

  The user picks some or all and **commits with a message**. **Commit** (local, works
  offline) and **Push** are separate buttons. The status bar shows "N commits not pushed".
- **Undo journal.** Before each operation, the current content of every file it will touch
  is stored with `git hash-object -w` (these blobs are kept by git), together with whether
  the file existed. Edit → Undo restores the last operation's files if they haven't changed
  since. This replaces commit-based undo and works without any commits.
- **Per-item history and diffs**: `git log --follow` for the item's files (and across
  renames via the UID); a visual SVG diff for symbols and footprints; a field diff for parts;
  "revert this item to this version" (writes the files as a pending change).
- **Team use:**
  - periodic `git fetch` shows "N new changes from others" and offers Pull;
  - one file per item keeps conflicts rare;
  - during a conflict, editing is locked (as today) and the view lists the conflicting items
    and suggests an external tool.
- **Remove** `commit_operation`'s outside-change recording (`git.rs`: `record()`, the
  temporary index) and update the tests, because pending changes replace it.

---

## 9. Stock library source (an honest answer)

- KiCad's libraries are public git repos on GitLab, tagged per KiCad release:
  - `gitlab.com/kicad/libraries/kicad-symbols` (for KiCad 10, stored unpacked as
    `.kicad_symdir`, which matches our format);
  - `kicad-footprints`;
  - `kicad-packages3D` (3D models);
  - `kicad-packages3D-source`;
  - templates.
- So **yes, the app can pull stock without a local KiCad library install**:
  - **Symbols and footprints**: download the tag archive matching the installed KiCad
    version (one zip per repo, for example `…/-/archive/<tag>/kicad-footprints-<tag>.zip`)
    into the app cache, and index it like the installed folder.
  - **3D models**: very large. The installed `3dmodels` folder here is 3.2 GB, against 197 MB
    for footprints and 530 MB for symbols, which are stored in both formats. So **don't
    download the models repo whole**. Fetch each model on demand when its footprint is
    imported, through GitLab's raw file URL (`…/kicad-packages3D/-/raw/<tag>/<Lib>.3dshapes/<Name>.step`).
- **Caveats:**
  - archive and tag URLs and sizes still need checking in Phase A (I haven't downloaded
    them);
  - GitLab rate-limits anonymous requests, which is fine for per-item model fetches;
  - it needs internet access the first time.
- **Plan:** the stock source is a setting.
  - **Installed KiCad**: default when found; instant and offline.
  - **Downloaded snapshot**: used when there's no local install, or chosen explicitly.

  `stock.rs` already abstracts the stock folder, so a cached snapshot folder fits without
  changing the import code. Models are fetched per item.

---

## 10. 3D models: Git LFS from the start

My recommendation is LFS from the start. Adding it later means `git lfs migrate`, which
rewrites history, and with several users and devices every clone would have to be
re-cloned. Models are the only big binaries, and stock STEP files often run from hundreds
of KB to several MB each.

- `kicatalog init` writes `.gitattributes` with
  `models/** filter=lfs diff=lfs merge=lfs -text` (for `.step .stp .wrl`), and the doctor
  checks for `git lfs`. Git for Windows ships it; it's installed here (3.7.0).
- Caveat: hosting quotas. GitHub limits free LFS storage and bandwidth; check the current
  limits for your plan. A self-hosted or other git host is the alternative.
- Your existing library repo is new and small, so it can be converted now with little
  disruption.

---

## 11. Curation: what Relaxed and Strict mean, and what KLC would look like

**Rule levels**: off, note, warning, error.
- **Error** blocks the action (create, import, rename, save) and offers the fix.
- **Warning** allows the action and lists the problem in Health.

| | Relaxed (default) | Strict |
|---|---|---|
| Naming conventions | warning; the conforming name is suggested at create and import | error; you must accept the suggestion or waive the rule |
| Required properties (description, datasheet, footprint layers) | warning | error |
| Part with check errors | kept out of KiCad (as today) | kept out of KiCad (as today) |
| Releasing a part | allowed with warnings | needs zero warnings, or waivers |
| Importing a stock item that breaks the rules | imported, warning shown | blocked until fixed or waived |

**Conventions with KLC.** A Conventions tab in Registry lists rules in groups (Symbols,
Footprints, 3D models, Parts). Each row shows:
- a one-line description;
- the level;
- parameters where the rule has them (for example the naming pattern);
- a source link (`klc.kicad.org`);
- how many items fail it today.

Example rows (illustrative only; every rule's exact wording and numbers are taken from
klc.kicad.org when implemented):
- footprint has a courtyard on F.CrtYd;
- footprint has a fabrication outline on F.Fab;
- symbol pins on a 100 mil grid;
- footprint name follows the KiCad naming pattern for its package family.

Changing a level updates Health immediately. Presets: "KLC (KiCad stock)" by default; more
are listed in `docs/future-features.md`.

**Waivers**: Waive… on a health row records `{rule, item uid, reason, author, date}` in
`registry/waivers.toml`. The Health view has a Waivers tab where they can be listed,
filtered, and revoked. A waiver whose item no longer fails that rule is shown as stale and
offered for cleanup.

---

## 12. Roadmap

| Phase | Content |
|---|---|
| **0** | Decisions recorded in CLAUDE.md (done). KiCad round-trip testing continues in parallel |
| **A** | **KiCad integration investigation** (§2) and `docs/kicad-integration.md`. Then the KiCad endpoint robustness fix and request telemetry (§7.1–2), which are small and make the spikes easier to observe |
| **B** | **Git review mode** (§8): no automatic commits, Changes view, undo journal. Done early, because it changes how every operation behaves. Also LFS in `init` (§10) and the HTTP nickname in the repo |
| **C** | **Tauri shell** (§3): tray, autostart, single instance, native menu, wizard, library switcher. Then the **UI restructure** (§4): sidebar, status bar, context menus, command registry and palette; split `App.svelte` into views |
| **D** | **New-part speed** (§6): Digi-Key lookup, type defaults and package rules, combined pickers, file import. **Lifecycle and revisions** (§5), plus the project-check warnings |
| **E** | **"Edit in KiCad" and other integration features** that Phase A proved possible; watchers and project notifications (§7.4) |
| **F** | **Curation** (§11): registry GUI, conventions engine with the KLC preset, levels and profiles, waivers, gates; grouped categories; E-series generator (§5) |
| **G** | Stock snapshot download (§9), per-item history and visual diffs, Mouser lookup, the optional "What KiCad sees" preview |

Each phase ends with `cargo test`, `npm run check`, a manual KiCad round trip, and updates
to CLAUDE.md and `docs/overview.md`.

**Critical files:**
- `crates/kicatalog-server/src/api.rs` (operations, KiCad endpoints, telemetry);
- `crates/kicatalog-core/src/git.rs` (review mode, undo journal);
- `crates/kicatalog-core/src/ops.rs` (stop committing, journal hook);
- `crates/kicatalog-core/src/parts.rs` and `registry.rs` (lifecycle, choices, categories,
  type defaults);
- `crates/kicatalog-core/src/schematic.rs` (lifecycle warnings);
- `crates/kicatalog-core/src/kicad_http.rs` (category paths, new fields);
- `crates/kicatalog-core/src/stock.rs` (snapshot source);
- `crates/kicatalog-server/src/settings.rs`;
- `ui/src/App.svelte` (split into views);
- new: a `src-tauri/` crate and `ui/src/lib/commands.ts`.

---

## 13. Answered questions (2026-12-11)

- **Generic parts**: postponed, but the design keeps them possible (§5).
- **Commits**: local commits allowed; Push is separate.
- **Released parts**: revision system, yes.
- **Inventory and BOM**: out of scope; BOM comes from KiCad.
- **Distributors**: Digi-Key first; no credentials yet.

---

## Verification

- **Phase A**: every row of the capability matrix has reproducible steps and a verdict,
  checked on KiCad 10.0.8.
- **Tests**:
  - KiCad endpoints return 200 with the last good data after a failed rebuild;
  - telemetry detects a stale category set;
  - operations leave the working tree dirty with no new commit;
  - undo journal round trip;
  - lifecycle warnings in the schematic check;
  - all KiCad name uses go through `kicad_name()`;
  - category path flattening;
  - generator output goes through the templates.
- **Manual KiCad round trip** (Windows):
  - wizard on a clean config;
  - place a draft part and see the project-check warning;
  - release it, revise it, Update Symbols;
  - add a category and see "restart needed";
  - start KiCad before KiCatalog and see that detection;
  - Commit, then Push, from the Changes view.
