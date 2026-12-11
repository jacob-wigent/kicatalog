# KiCad integration: what is possible (KiCad 10.0.8)

Phase A of `docs/plan.md`. Findings from 2026-12-11 come from three sources:
- reading KiCad's source at tag `10.0.8` on gitlab.com/kicad/code/kicad;
- running `kicad-cli`;
- querying KiCad's GitLab library repos.

Items marked **needs a KiCad session** still need someone at the KiCad window; see the
checklist at the end.

## Summary

| # | Question | Verdict | How we know |
|---|---|---|---|
| 1 | Open the Symbol or Footprint Editor from outside | **Not usable in 10.0.8.** It can't target a specific item, and the symbol editor action probably misfires | Source (needs a KiCad session to confirm) |
| 2 | Eeschema through the IPC API | **Very limited**: "which schematic is open", plus generic item create, update and delete. No RunAction, no selection, no library calls | Source |
| 3 | Footprint Editor on a specific footprint | **No.** `kicad.exe --frame fpedit <file>` only opens an unsaved copy (M0) | M0 + source |
| 4 | Place a linked part from the clipboard ("Copy for KiCad") | **Likely yes.** Paste accepts plain S-expression text and keeps the `lib_id` | Source; **needs a KiCad session** |
| 5 | Make KiCad re-read categories without a restart | **Unknown.** The new connection log can now show it | **Needs a KiCad session** |
| 6 | Auto-discover projects | **Yes**: `kicad.json` → `file_history` lists recent `.kicad_pro` paths | Config file |
| 7 | Remote Symbols panel placing linked parts | **No.** It always saves into its own local library first | Source |
| 8 | Is a project open in KiCad | **Yes** (`~*.lck` lock files, already used by Relink); library files have no lock | M3 |
| 9 | `kicad-cli` writing a `.kicad_symdir` | **Yes**: `sym upgrade --force -o <name>.kicad_symdir/ <lib>.kicad_sym` (the trailing slash matters) | Ran it |
| – | Stock libraries without a local KiCad install | **Yes**: tagged GitLab repos, tag archives, and per-file raw downloads | Queried GitLab |

**What this means for the plan:**
- "Edit in KiCad" will be a well-made fallback, not a deep link: bring KiCad forward or launch
  it, and copy `Lib:Name` to the clipboard for the editor's filter box.
- The most promising new integration is **"Copy for KiCad"** (#4). The Remote Symbols panel
  is not worth pursuing for placement.
- Worth asking upstream for: an API command to open a library item in its editor, and
  RunAction support in Eeschema.

## Details

### 1–3. IPC API (`api/`, `common/api/`, `eeschema/api/`, `pcbnew/api/`)

- **What Eeschema registers** (`eeschema/api/api_handler_sch.cpp`, through
  `API_HANDLER_EDITOR`):
  - `GetOpenDocuments` (returns the current schematic file name);
  - `BeginCommit`, `EndCommit`, `CreateItems`, `UpdateItems`, `DeleteItems`, `HitTest`.

  Nothing else. In particular there is **no `RunAction`** for Eeschema, so no Eeschema
  menu action can be triggered from outside.
- **What the PCB editor registers** (`pcbnew/api/api_handler_pcb.cpp`): about 50 commands,
  including `RunAction`. The proto file itself warns that tool actions "are specifically
  *not* an API" and may change.
- **Common commands**: `GetVersion`, `GetKiCadBinaryPath`, `Ping`, net classes, text
  variables, text metrics, and plugin settings path.
- **Opening an editor**: `common.Control.showSymbolEditor` and `showFootprintEditor` are
  handled by `COMMON_CONTROL::ShowPlayer`, which every editor has (`common_control.cpp`).
  It opens or raises the editor frame. It has no way to choose a library item.
- **Probable bug.** The API's RunAction handler calls
  `GetToolManager()->RunAction( name, true )`.
  - In 10.0.8 the second argument is the action *parameter* (`tool_manager.h`). It replaces
    the action's own parameter (`TOOL_MANAGER::doRunAction`: "if aParam.has_value()
    event.SetParameter(aParam)").
  - `ShowPlayer` then reads `Parameter<FRAME_T>()` from a `bool`. That fails the any-cast,
    and the code falls back to `FRAME_T()`, which is `FRAME_SCH`, the schematic editor.
  - So through the API, "show symbol editor" most likely opens or raises the **schematic
    editor**, or shows an assert dialog.
  - Not confirmed at runtime. Enabling the API server needs a KiCad config change, which
    was left for a supervised session.
- **The API server is off by default**: `api.enable_server` in `kicad_common.json`, or
  Preferences → Plugins → Enable KiCad API.

### 4. Clipboard paste (`eeschema/tools/sch_editor_control.cpp`)

- `SCH_EDITOR_CONTROL::Paste` reads the clipboard in this order:
  1. KiCad's own clipboard format;
  2. **plain text that parses as KiCad S-expressions**;
  3. an image.
- Text is parsed with `SCH_IO_KICAD_SEXPR::LoadContent`. Anything that doesn't parse is
  pasted as a text item.
- For each pasted symbol, `ChoosePasteLibSymbol` takes the library symbol from the
  **clipboard's own `lib_symbols`** first, then from the destination sheet. The instance
  keeps its `lib_id`.
- So text holding a `lib_symbols` entry named `KiCatalog:<MPN>` and a `symbol` instance with
  `(lib_id "KiCatalog:<MPN>")` should paste as a normal linked part. Update Symbols from
  Library would then work on it as usual.
- Still needed: the exact text KiCad itself puts on the clipboard (checklist step 4), so
  KiCatalog can generate the same thing.
- An idea for later: a "Copy for KiCad" button on each part, and on search results in a
  future parametric search.

### 5. Re-reading the category list

- M0 observed that a new category needs a full KiCad restart, and that reopening Eeschema
  wasn't enough.
- Untested: whether closing *Preferences → Manage Symbol Libraries* with OK reloads the
  HTTP library. The KiCad view's **Connection** tab now logs every KiCad request, so a
  fresh `categories.json` request shows it directly.

### 7. Remote Symbols panel (`eeschema/widgets/panel_remote_symbol.cpp`)

- RPC commands: `NEW_SESSION`, `GET_KICAD_VERSION`, `LIST_SUPPORTED_VERSIONS`,
  `CAPABILITIES`, `GET_SOURCE_INFO`, `REMOTE_LOGIN`, `PLACE_COMPONENT`, `DL_COMPONENT`,
  `DL_SYMBOL`, `DL_FOOTPRINT`, `DL_SPICE`. `DL_3DMODEL` is handled in the download branch
  but isn't listed separately.
- Every placement goes through `receiveSymbol` or `receiveComponent`. These save the symbol
  into a local `.kicad_sym` with the nickname `<remote prefix>_<library>`, then place it
  from there. The placed `lib_id` therefore always points at that copy, never at
  `KiCatalog:<MPN>`.
- **Verdict: not suitable for placing KiCatalog parts.** The panel could still host a search
  page inside Eeschema, with placement done by "Copy for KiCad" (#4), if web-view clipboard
  access works. Low priority.

### 9. `kicad-cli sym upgrade` to a symdir

```
kicad-cli sym upgrade --force -o Device.kicad_symdir/ Device.kicad_sym   → folder, 537 files
kicad-cli sym upgrade --force -o Device.kicad_symdir  Device.kicad_sym   → a single FILE with that name
```

This corrects the earlier note that `kicad-cli` can't produce a symdir.

**Side finding:** the stock `Device.kicad_sym` and `Device.kicad_symdir` that KiCad 10.0.8
ships are **not the same revision**.
- 17 symbols differ: positions and line widths, `Opamp_Dual` and `Opamp_Quad` exist only
  in the symdir, and `L_Polarized` and `Thermal_Jumper` only in the `.kicad_sym`.
- KiCad's stock table uses the `.kicad_sym`, but KiCatalog imports from the symdir
  (`stock.rs`).
- So an imported symbol can differ slightly from the stock one seen in KiCad's chooser. It
  isn't harmful, but it's worth knowing. The GitLab repo, which stores only symdirs, is
  probably the newer source.

### Stock libraries from GitLab

- `gitlab.com/kicad/libraries/{kicad-symbols, kicad-footprints, kicad-packages3D}` have
  tags matching KiCad releases (`10.0.8`, `10.0.9-rc1`, …).
- The symbols repo stores only `.kicad_symdir` folders.
- Tag archives download as zip: `…/-/archive/<tag>/<repo>-<tag>.zip`.
- Single files download raw: `…/kicad-packages3D/-/raw/<tag>/Resistor_SMD.3dshapes/R_0603_1608Metric.step`
  returned 40 KB.
- Installed sizes here: symbols 530 MB (both formats), footprints 197 MB, 3D models 3.2 GB.
  So download symbols and footprints as snapshots, and fetch models one at a time.

## Done in this phase

- **KiCad endpoints never error.** Each list response is built inside a panic guard, and the
  last good response is served if building fails. The index lock tolerates poisoning
  (`crates/kicatalog-server/src/telemetry.rs`).
- **Request telemetry.** `GET /api/kicad/connection` reports:
  - a plain-language state: connected, restart needed, wrong token, not loaded, idle, or
    KiCad not running;
  - the KiCad version (from the user agent);
  - the last request time and when categories were loaded;
  - the last 50 requests.

  Only requests with a `KiCad/` user agent count towards the state; others are just
  logged. It appears in the UI as KiCad… → **Connection**.

## Checklist for a KiCad session (about 15 minutes)

KiCatalog must be running (it is started from `kicatalog serve`). Keep the KiCatalog UI open
at http://127.0.0.1:7766 → KiCad… → **Connection** throughout. Write down what you see at
each step.

1. **Baseline.** With KiCad closed, Connection says "KiCad isn't running".
2. **Connect.** Start KiCad, open `kicatalog-test`, and open the schematic.
   - Connection should say "Connected to KiCad" and show the version.
   - Check the request log: does the client column show `KiCad/10.0.8…`? This confirms the
     user-agent assumption. If it says something else, tell me.
3. **Place.** Place `RES-0603-10k-0.1W-1%` from *KiCatalog - Resistors*. Check its fields
   on the canvas and in Properties. This is the first real place round trip from M2/M3.
4. **Clipboard (#4).**
   1. Select the placed resistor and press Ctrl+C.
   2. Open Notepad, press Ctrl+V, and save as
      `C:\Users\Jacob\Engineering\Electronics\kicatalog-test\spike\clipboard-part.txt`.
   3. In Notepad, select all and copy again. This puts it on the clipboard as plain text.
   4. In Eeschema, press Ctrl+V and click to place.
   5. Open the new symbol's Properties: is the library link `KiCatalog:RES-0603-10k-0.1W-1%`?
      Does Tools → Update Symbols from Library accept it?
5. **Reload (#5).**
   - Preferences → Manage Symbol Libraries → OK, with no changes. Does a new
     `categories.json` appear in the request log?
   - Close the schematic editor and reopen it. Does one appear then?
6. **IPC API (#1).** This is optional and the longest step.
   1. In KiCad: Preferences → Plugins → enable the KiCad API (or set `api.enable_server`
      to true), then restart KiCad.
   2. Open `kicatalog-test` and its **PCB** (RunAction only exists in the PCB editor).
   3. In a terminal, run:
      `python -m venv %TEMP%\kipy && %TEMP%\kipy\Scripts\pip install kicad-python && %TEMP%\kipy\Scripts\python C:\Users\Jacob\Engineering\Electronics\kicatalog-test\spike\api_probe.py`
   4. For each action it runs, note which window opened (Footprint Editor, Symbol Editor,
      Schematic Editor, an assert dialog, or nothing).
   5. Turn the API back off afterwards if you don't want it on.

Then tell me the results, or just paste the probe output and point me at
`clipboard-part.txt`.
