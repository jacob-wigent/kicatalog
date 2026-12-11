<script lang="ts">
  import { onMount } from 'svelte';
  import { api, type FootprintEntry, type Index, type Kind, type LibraryEntry, type OpResult, type Problem, type Status, type SymbolEntry } from './lib/api';
  import Dialog, { type DialogSpec } from './lib/Dialog.svelte';
  import ImportDialog from './lib/ImportDialog.svelte';
  import KicadPanel from './lib/KicadPanel.svelte';
  import PartsView from './lib/PartsView.svelte';
  import Preview from './lib/Preview.svelte';

  type Item = SymbolEntry | FootprintEntry;
  type Selection = { kind: Kind; lib: string; name?: string };
  type Toast = { id: number; text: string; tone: 'ok' | 'warn' | 'error' };

  let status = $state<Status | null>(null);
  let index: Index = $state({
    libraries: [],
    symbols: [],
    footprints: [],
    parts: [],
    registry: {
      params: {},
      common: { label: '', params: [], required: [], value: '', description: '', only_if: {} },
      types: {},
      using_defaults: false,
      problems: [],
    },
    problems: [],
  });
  let version = $state(0);
  let kind: Kind = $state('symbol');
  let query = $state('');
  let expanded: Set<string> = $state(new Set());
  let selection = $state<Selection | null>(null);
  let dialog = $state<DialogSpec | null>(null);
  let importing = $state(false);
  let showProblems = $state(false);
  let toasts: Toast[] = $state([]);
  let loadError = $state('');
  let mode = $state<'parts' | 'library'>('parts');
  let partId = $state<string | null>(null);
  let showKicad = $state(false);

  async function reload() {
    try {
      [status, index] = await Promise.all([api.status(), api.index()]);
      version++;
      loadError = '';
    } catch (e) {
      loadError = (e as Error).message;
    }
  }
  // Deep links: #part/<id>, #symbol/<lib>/<name> or #footprint/<lib> select that item.
  function fromHash() {
    const [k, lib, name] = location.hash.slice(1).split('/').map(decodeURIComponent);
    if (k === 'kicad') {
      showKicad = true;
    } else if (k === 'part' && lib) {
      mode = 'parts';
      partId = lib;
    } else if ((k === 'symbol' || k === 'footprint') && lib) {
      mode = 'library';
      kind = k;
      selection = { kind: k, lib, name: name || undefined };
      if (name) expanded.add(`${k}:${lib}`);
    }
  }
  onMount(() => {
    fromHash();
    reload();
    window.addEventListener('hashchange', fromHash);
    return () => window.removeEventListener('hashchange', fromHash);
  });
  $effect(() => {
    const s = selection;
    const h =
      mode === 'parts'
        ? partId
          ? `#part/${encodeURIComponent(partId)}`
          : ''
        : s
          ? '#' + [s.kind, s.lib, s.name].filter(Boolean).map((p) => encodeURIComponent(p!)).join('/')
          : '';
    if (h !== location.hash) history.replaceState(null, '', h || location.pathname);
  });

  function toast(text: string, tone: Toast['tone'] = 'ok') {
    const id = Date.now() + Math.random();
    toasts = [...toasts, { id, text, tone }];
    setTimeout(() => (toasts = toasts.filter((t) => t.id !== id)), tone === 'error' ? 8000 : 4000);
  }

  function report(r: OpResult) {
    toast(r.commit ? `${r.message} (commit ${r.commit})` : r.message);
    for (const w of r.warnings) toast(w, 'warn');
  }

  async function runOp(body: Record<string, unknown>, select?: Selection | null): Promise<OpResult> {
    const r = await api.op(body);
    report(r);
    await reload();
    if (select !== undefined) selection = select;
    if (select?.name) expanded.add(`${select.kind}:${select.lib}`);
    return r;
  }

  function showPart(id: string) {
    mode = 'parts';
    partId = id;
  }

  let usersOfSelection = $derived.by(() => {
    const uid = selItem?.uid;
    return uid ? index.parts.filter((p) => p.symbol === uid || p.footprint === uid) : [];
  });

  // ------------------------------------------------------------ tree

  const items = (k: Kind): Item[] => (k === 'symbol' ? index.symbols : index.footprints);
  const haystack = (it: Item) =>
    `${it.lib}:${it.name} ${it.description} ${'keywords' in it ? it.keywords : it.tags}`.toLowerCase();

  let terms = $derived(query.toLowerCase().split(/\s+/).filter(Boolean));
  let libs = $derived(index.libraries.filter((l) => l.kind === kind).sort((a, b) => a.name.localeCompare(b.name)));
  let filtered = $derived.by(() => {
    const byLib = new Map<string, Item[]>();
    for (const it of items(kind)) {
      if (terms.length && !terms.every((t) => haystack(it).includes(t))) continue;
      const list = byLib.get(it.lib) ?? [];
      list.push(it);
      byLib.set(it.lib, list);
    }
    for (const list of byLib.values()) list.sort((a, b) => a.name.localeCompare(b.name));
    return byLib;
  });
  let visibleLibs = $derived(terms.length ? libs.filter((l) => filtered.has(l.name)) : libs);
  let problemsByItem = $derived.by(() => {
    const m = new Map<string, Problem[]>();
    for (const p of index.problems) {
      const key = `${p.kind}:${p.lib}:${p.name ?? ''}`;
      m.set(key, [...(m.get(key) ?? []), p]);
    }
    return m;
  });
  let problemCounts = $derived({
    error: index.problems.filter((p) => p.severity === 'error').length,
    warning: index.problems.filter((p) => p.severity === 'warning').length,
    info: index.problems.filter((p) => p.severity === 'info').length,
  });

  function toggle(lib: string) {
    const key = `${kind}:${lib}`;
    if (expanded.has(key)) expanded.delete(key);
    else expanded.add(key);
    expanded = new Set(expanded);
  }
  const isOpen = (lib: string) => terms.length > 0 || expanded.has(`${kind}:${lib}`);
  const isSel = (lib: string, name?: string) => selection?.kind === kind && selection.lib === lib && selection.name === name;
  const worst = (ps: Problem[] | undefined) =>
    ps?.some((p) => p.severity === 'error') ? 'error' : ps?.some((p) => p.severity === 'warning') ? 'warning' : null;

  // ------------------------------------------------------------ selection

  let selLib: LibraryEntry | undefined = $derived(
    selection ? index.libraries.find((l) => l.kind === selection!.kind && l.name === selection!.lib) : undefined,
  );
  let selItem: Item | undefined = $derived(
    selection?.name ? items(selection.kind).find((i) => i.lib === selection!.lib && i.name === selection!.name) : undefined,
  );
  let selSymbol = $derived(selection?.kind === 'symbol' ? (selItem as SymbolEntry | undefined) : undefined);
  let selFootprint = $derived(selection?.kind === 'footprint' ? (selItem as FootprintEntry | undefined) : undefined);
  let selProblems = $derived(selection ? (problemsByItem.get(`${selection.kind}:${selection.lib}:${selection.name ?? ''}`) ?? []) : []);
  let editableLibs = $derived(
    index.libraries.filter((l) => l.kind === selection?.kind && l.format !== 'single_file').map((l) => l.name),
  );

  // ------------------------------------------------------------ actions

  const label = (k: Kind) => (k === 'symbol' ? 'symbol' : 'footprint');

  function newLibrary() {
    dialog = {
      title: `New ${label(kind)} library`,
      fields: [{ key: 'name', label: 'Name' }],
      confirm: 'Create',
      run: ({ name }) => runOp({ op: 'create_library', kind, name }, { kind, lib: name }),
    };
  }

  function renameLibrary(l: LibraryEntry) {
    dialog = {
      title: `Rename library ${l.name}`,
      message: l.kind === 'footprint' ? 'Symbols that default to its footprints and its 3D model folder are updated too.' : undefined,
      fields: [{ key: 'name', label: 'New name', value: l.name }],
      confirm: 'Rename',
      run: ({ name }) => runOp({ op: 'rename_library', kind: l.kind, old: l.name, new: name }, { kind: l.kind, lib: name }),
    };
  }

  function deleteLibrary(l: LibraryEntry) {
    dialog = {
      title: `Delete library ${l.name}?`,
      message: 'The empty library folder and its table entry are removed (recoverable from git history).',
      fields: [],
      confirm: 'Delete',
      danger: true,
      run: () => runOp({ op: 'delete_library', kind: l.kind, name: l.name }, null),
    };
  }

  // Symbol names never contain spaces; the server applies the same rule.
  const itemName = (k: Kind, name: string) => (k === 'symbol' ? name.trim().replace(/\s/g, '_') : name);

  function renameItem(it: Item, k: Kind) {
    dialog = {
      title: `Rename ${label(k)} ${it.lib}:${it.name}`,
      message:
        k === 'symbol'
          ? 'Derived symbols are updated to the new name. Spaces become underscores.'
          : 'Symbols that default to this footprint are updated, and its 3D models are renamed with it.',
      fields: [{ key: 'name', label: 'New name', value: it.name }],
      confirm: 'Rename',
      run: ({ name }) => {
        const n = itemName(k, name);
        return runOp({ op: 'rename_item', kind: k, lib: it.lib, old: it.name, new: n }, { kind: k, lib: it.lib, name: n });
      },
    };
  }

  function copyItem(it: Item, k: Kind) {
    dialog = {
      title: `Copy ${label(k)} ${it.lib}:${it.name}`,
      message:
        k === 'symbol'
          ? 'The copy gets a new identity. Missing parent symbols are copied along. Spaces become underscores.'
          : 'The copy gets a new identity and its own copy of the 3D models.',
      fields: [
        { key: 'dst', label: 'To library', value: it.lib, options: editableLibs },
        { key: 'name', label: 'Name', value: `${it.name}_copy` },
      ],
      confirm: 'Copy',
      run: ({ dst, name }) => {
        const n = itemName(k, name);
        return runOp({ op: 'copy_item', kind: k, lib: it.lib, name: it.name, dst_lib: dst, new_name: n }, { kind: k, lib: dst, name: n });
      },
    };
  }

  function moveItem(it: Item, k: Kind) {
    const others = editableLibs.filter((l) => l !== it.lib);
    dialog = {
      title: `Move ${label(k)} ${it.lib}:${it.name}`,
      message: others.length ? 'The item keeps its identity, so parts that use it are unaffected.' : 'Create another library first.',
      fields: others.length ? [{ key: 'dst', label: 'To library', options: others }] : [],
      confirm: 'Move',
      run: ({ dst }) =>
        others.length
          ? runOp({ op: 'move_item', kind: k, lib: it.lib, name: it.name, dst_lib: dst }, { kind: k, lib: dst, name: it.name })
          : Promise.resolve(),
    };
  }

  function deleteItem(it: Item, k: Kind) {
    dialog = {
      title: `Delete ${label(k)} ${it.lib}:${it.name}?`,
      message: 'The file is removed and the change committed (recoverable from git history).',
      fields: [],
      confirm: 'Delete',
      danger: true,
      run: () => runOp({ op: 'delete_item', kind: k, lib: it.lib, name: it.name }, { kind: k, lib: it.lib }),
    };
  }

  async function fix(p: Problem) {
    const body: Record<string, unknown> = { op: p.fix };
    if (p.fix === 'assign_uids' && p.kind && p.lib) Object.assign(body, { kind: p.kind, lib: p.lib });
    if (p.fix === 'regenerate_uid') Object.assign(body, { kind: p.kind, lib: p.lib, name: p.name });
    if (p.fix === 'convert_to_symdir') Object.assign(body, { lib: p.lib });
    if (p.fix === 'bind_models' && p.lib && p.name) Object.assign(body, { lib: p.lib, name: p.name });
    // init_registry, sync_tables and normalize_symbol_names need no arguments.
    try {
      await runOp(body);
    } catch (e) {
      toast((e as Error).message, 'error');
    }
  }

  async function act(f: () => Promise<unknown>) {
    try {
      await f();
    } catch (e) {
      toast((e as Error).message, 'error');
    }
  }

  async function copyName(it: Item) {
    await navigator.clipboard.writeText(it.name);
    toast(`Copied "${it.name}"; paste it into the KiCad editor's filter box`);
  }

  async function rescan() {
    await act(async () => {
      await api.rescan();
      await reload();
      toast('Rescanned library');
    });
  }

  const fixLabel: Record<string, string> = {
    assign_uids: 'Assign ids',
    regenerate_uid: 'New id',
    sync_tables: 'Sync tables',
    convert_to_symdir: 'Convert',
    bind_models: 'Bind models',
    normalize_symbol_names: 'Replace spaces',
    init_registry: 'Create registry files',
  };
</script>

<div class="app">
  <header class="top">
    <strong>KiCatalog</strong>
    <div class="modes">
      <button class:active={mode === 'parts'} onclick={() => (mode = 'parts')}>Parts ({index.parts.length})</button>
      <button class:active={mode === 'library'} onclick={() => (mode = 'library')}>Symbols &amp; footprints</button>
    </div>
    <span class="muted path" title={status?.library}>{status?.library ?? ''}</span>
    <span class="spacer"></span>
    {#if status?.git.is_repo}
      <span class="git" title="Library repo git status">
<span class="muted">git</span> {status.git.branch ?? 'detached'}
        {#if status.git.in_progress}<b class="bad">{status.git.in_progress} in progress</b>{/if}
        {#if status.git.conflicts}<b class="bad">{status.git.conflicts} conflicts</b>{/if}
        {#if status.git.dirty}<span class="warn">{status.git.dirty} uncommitted</span>{/if}
        {#if status.git.ahead}<span>↑{status.git.ahead}</span>{/if}
        {#if status.git.behind}<span>↓{status.git.behind}</span>{/if}
      </span>
    {:else if status}
      <span class="warn">not a git repo</span>
    {/if}
    <button class:has={index.problems.length} onclick={() => (showProblems = !showProblems)}>
      Health: {#if problemCounts.error}<b class="bad">{problemCounts.error} errors</b>{/if}
      {#if problemCounts.warning}<b class="warn">{problemCounts.warning} warnings</b>{/if}
      {#if problemCounts.info}<span class="muted">{problemCounts.info} notes</span>{/if}
      {#if !index.problems.length}<span class="good">OK</span>{/if}
    </button>
    <button onclick={() => (showKicad = true)} title="Set up KiCad and check project schematics">KiCad…</button>
    <button onclick={rescan}>Rescan</button>
    <button class="primary" onclick={() => (importing = true)}>Import from KiCad…</button>
  </header>

  {#if loadError}
    <div class="banner">Cannot reach the KiCatalog backend: {loadError}</div>
  {/if}

  {#if mode === 'parts'}
    <PartsView {index} {version} runOp={(b) => runOp(b)} {toast} bind:selectedId={partId} />
  {:else}
  <main class="panes">
    <aside class="tree">
      <div class="tabs">
        <button class:active={kind === 'symbol'} onclick={() => (kind = 'symbol')}>Symbols ({index.symbols.length})</button>
        <button class:active={kind === 'footprint'} onclick={() => (kind = 'footprint')}>Footprints ({index.footprints.length})</button>
      </div>
      <div class="search">
        <input placeholder="Filter by name, description, keywords" bind:value={query} />
        <button title="New library" onclick={newLibrary}>+ Library</button>
      </div>
      <ul class="libs">
        {#each visibleLibs as l (l.name)}
          {@const libWorst = worst(problemsByItem.get(`${kind}:${l.name}:`))}
          <li>
            <div class="row lib" class:sel={isSel(l.name)}>
              <button class="twisty" onclick={() => toggle(l.name)} aria-label="Expand">{isOpen(l.name) ? '▾' : '▸'}</button>
              <button class="label" onclick={() => (selection = { kind, lib: l.name })} ondblclick={() => toggle(l.name)}>
                {l.name}
                <span class="muted">{terms.length ? (filtered.get(l.name)?.length ?? 0) : l.item_count}</span>
                {#if l.format === 'single_file'}<span class="tag">file</span>{/if}
                {#if libWorst}<span class="dot {libWorst}"></span>{/if}
              </button>
            </div>
            {#if isOpen(l.name)}
              <ul>
                {#each filtered.get(l.name) ?? [] as it (it.name)}
                  {@const w = worst(problemsByItem.get(`${kind}:${l.name}:${it.name}`))}
                  <li>
                    <button class="row item" class:sel={isSel(l.name, it.name)} onclick={() => (selection = { kind, lib: l.name, name: it.name })}>
                      {it.name}
                      {#if 'extends' in it && it.extends}<span class="muted">← {it.extends}</span>{/if}
                      {#if w}<span class="dot {w}"></span>{/if}
                    </button>
                  </li>
                {/each}
              </ul>
            {/if}
          </li>
        {:else}
          <li class="empty muted">
            {#if terms.length}No matches.{:else}No {label(kind)} libraries yet. Create one with “+ Library”, then import from KiCad.{/if}
          </li>
        {/each}
      </ul>
    </aside>

    <section class="center">
      {#if selItem && selection}
        <Preview
          source="repo"
          kind={selection.kind}
          lib={selItem.lib}
          name={selItem.name}
          units={selSymbol?.unit_count ?? 1}
          {version}
        />
      {:else}
        <div class="placeholder muted">{selLib ? `Library ${selLib.name}` : 'Select a symbol or footprint'}</div>
      {/if}
    </section>

    <aside class="props">
      {#if selItem && selection}
        {@const it = selItem}
        {@const k = selection.kind}
        <h3 class="mono">{it.lib}:{it.name}</h3>
        <div class="actions">
          <button onclick={() => renameItem(it, k)}>Rename</button>
          <button onclick={() => copyItem(it, k)}>Copy to…</button>
          <button onclick={() => moveItem(it, k)}>Move to…</button>
          <button class="danger" onclick={() => deleteItem(it, k)}>Delete</button>
          <button title="Copy the name for KiCad's editor filter" onclick={() => act(() => copyName(it))}>Copy name</button>
        </div>
        {#if selProblems.length}
          <div class="problems">
            {#each selProblems as p (p.code + p.message)}
              <div class="problem {p.severity}">
                {p.message}
                {#if p.fix}<button onclick={() => fix(p)}>{fixLabel[p.fix] ?? p.fix}</button>{/if}
              </div>
            {/each}
          </div>
        {/if}
        <table>
          <tbody>
            <tr><th>Description</th><td>{it.description || '—'}</td></tr>
            {#if selSymbol}
              <tr><th>Keywords</th><td>{selSymbol.keywords || '—'}</td></tr>
              <tr><th>Reference</th><td>{selSymbol.reference}</td></tr>
              <tr><th>Pins / units</th><td>{selSymbol.pin_count} / {selSymbol.unit_count}</td></tr>
              {#if selSymbol.extends}<tr><th>Derived from</th><td>{selSymbol.extends}</td></tr>{/if}
              <tr><th>Default footprint</th><td class="mono">{selSymbol.footprint || '—'}</td></tr>
              <tr><th>Footprint filters</th><td class="mono">{selSymbol.fp_filters.join(' ') || '—'}</td></tr>
              <tr><th>Datasheet</th><td class="wrap">{selSymbol.datasheet && selSymbol.datasheet !== '~' ? selSymbol.datasheet : '—'}</td></tr>
            {/if}
            {#if selFootprint}
              <tr><th>Tags</th><td>{selFootprint.tags || '—'}</td></tr>
              <tr><th>Pads</th><td>{selFootprint.pad_count} ({selFootprint.pad_numbers} numbered)</td></tr>
              <tr><th>Attributes</th><td>{selFootprint.attributes.join(', ') || '—'}</td></tr>
              <tr>
                <th>3D models</th>
                <td>
                  {#each selFootprint.model_status as m (m.path)}
                    <div class="mono wrap" class:bad={!m.exists} class:warn={m.exists && !m.in_repo}>{m.path}</div>
                  {:else}—{/each}
                </td>
              </tr>
            {/if}
            <tr><th>Id</th><td class="mono">{it.uid ?? 'none'}</td></tr>
            <tr>
              <th>Used by parts</th>
              <td>
                {#each usersOfSelection as up (up.id)}
                  <button class="link inline" onclick={() => showPart(up.id)}>{up.mpn}</button>
                {:else}<span class="warn">none (orphan)</span>{/each}
              </td>
            </tr>
            <tr><th>File</th><td class="mono wrap">{it.path}</td></tr>
          </tbody>
        </table>
        <details>
          <summary>All properties ({it.properties.length})</summary>
          <table>
            <tbody>
              {#each it.properties as [key, value], i (i)}
                <tr><th class="mono">{key}</th><td class="wrap">{value}</td></tr>
              {/each}
            </tbody>
          </table>
        </details>
      {:else if selLib}
        {@const l = selLib}
        <h3>{l.name}</h3>
        <div class="actions">
          <button onclick={() => renameLibrary(l)} disabled={l.format === 'single_file'}>Rename</button>
          <button class="danger" onclick={() => deleteLibrary(l)} disabled={l.item_count > 0}>Delete</button>
          {#if l.format === 'single_file'}
            <button onclick={() => act(() => runOp({ op: 'convert_to_symdir', lib: l.name }))}>Convert to symdir</button>
          {/if}
        </div>
        {#if selProblems.length}
          <div class="problems">
            {#each selProblems as p (p.code + p.message)}
              <div class="problem {p.severity}">{p.message}</div>
            {/each}
          </div>
        {/if}
        <table>
          <tbody>
            <tr><th>Kind</th><td>{l.kind}</td></tr>
            <tr><th>Format</th><td>{l.format}</td></tr>
            <tr><th>Items</th><td>{l.item_count}</td></tr>
            <tr><th>In library table</th><td>{l.in_table ? 'yes' : 'no'}</td></tr>
            <tr><th>Folder</th><td class="mono wrap">{l.path}</td></tr>
          </tbody>
        </table>
      {:else}
        <div class="placeholder muted">Nothing selected</div>
      {/if}
    </aside>
  </main>
  {/if}

  {#if showProblems}
    <section class="drawer">
      <header>
        <strong>Health checks</strong>
        <span class="spacer"></span>
        {#if index.problems.some((p) => p.fix === 'assign_uids')}
          <button onclick={() => fix({ fix: 'assign_uids' } as Problem)}>Assign all missing ids</button>
        {/if}
        {#if index.problems.some((p) => p.fix === 'sync_tables')}
          <button onclick={() => fix({ fix: 'sync_tables' } as Problem)}>Sync library tables</button>
        {/if}
        {#if index.problems.some((p) => p.fix === 'bind_models')}
          <button onclick={() => fix({ fix: 'bind_models' } as Problem)}>Bind all 3D models</button>
        {/if}
        <button onclick={() => (showProblems = false)}>Close</button>
      </header>
      <ul>
        {#each index.problems as p, i (i)}
          <li class="problem {p.severity}">
            <span class="sev">{p.severity}</span>
            <button
              class="link"
              disabled={!p.part && (!p.kind || !p.lib)}
              onclick={() => {
                if (p.part) showPart(p.part);
                else if (p.kind && p.lib) {
                  mode = 'library';
                  kind = p.kind;
                  selection = { kind: p.kind, lib: p.lib, name: p.name ?? undefined };
                  if (p.name) expanded.add(`${p.kind}:${p.lib}`);
                }
              }}>{p.message}</button
            >
            {#if p.fix && p.fix !== 'assign_uids' && p.fix !== 'sync_tables'}<button onclick={() => fix(p)}>{fixLabel[p.fix] ?? p.fix}</button>{/if}
          </li>
        {:else}
          <li class="muted">No problems found.</li>
        {/each}
      </ul>
    </section>
  {/if}

  <div class="toasts">
    {#each toasts as t (t.id)}<div class="toast {t.tone}">{t.text}</div>{/each}
  </div>
</div>

{#if dialog}
  <Dialog spec={dialog} onclose={() => (dialog = null)} />
{/if}
{#if showKicad}
  <KicadPanel
    {toast}
    onclose={() => (showKicad = false)}
    onopenpart={(id) => {
      showKicad = false;
      showPart(id);
    }}
  />
{/if}
{#if importing}
  <ImportDialog
    initialKind={kind}
    libraries={index.libraries}
    onclose={() => (importing = false)}
    onimported={async (r, k, lib, name) => {
      report(r);
      await reload();
      kind = k;
      selection = { kind: k, lib, name: name ? itemName(k, name) : undefined };
      expanded.add(`${k}:${lib}`);
    }}
  />
{/if}

<style>
  .app {
    display: flex;
    flex-direction: column;
    height: 100%;
  }
  .app > :global(*) {
    flex: none;
  }
  /* Both the library panes and the parts view's panes stretch to fill the window. */
  .app > :global(.panes) {
    flex: 1;
    min-height: 0;
  }
  .top {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 5px 10px;
    background: var(--panel);
    border-bottom: 1px solid var(--border);
  }
  .modes {
    display: flex;
  }
  .modes button {
    border-radius: 0;
  }
  .modes button:first-child {
    border-radius: var(--radius) 0 0 var(--radius);
  }
  .modes button:last-child {
    border-radius: 0 var(--radius) var(--radius) 0;
    border-left: none;
  }
  .modes button.active {
    background: var(--select);
  }
  .link.inline {
    flex: none;
    margin-right: 8px;
    color: var(--accent);
  }
  .path {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
    max-width: 40vw;
  }
  .spacer {
    flex: 1;
  }
  .git {
    display: flex;
    gap: 6px;
  }
  .bad {
    color: var(--error);
  }
  .warn {
    color: var(--warning);
  }
  .good {
    color: var(--ok);
  }
  .banner {
    background: var(--error);
    color: white;
    padding: 4px 10px;
  }
  .panes {
    display: grid;
    grid-template-columns: minmax(240px, 22%) 1fr minmax(300px, 28%);
    min-height: 0;
  }
  .tree,
  .props {
    background: var(--panel);
    min-height: 0;
    overflow: hidden;
    display: flex;
    flex-direction: column;
  }
  .tree {
    border-right: 1px solid var(--border);
  }
  .props {
    border-left: 1px solid var(--border);
    overflow: auto;
    padding: 8px 10px;
  }
  .tabs {
    display: flex;
    border-bottom: 1px solid var(--border);
  }
  .tabs button {
    flex: 1;
    border: none;
    border-radius: 0;
    background: none;
    padding: 5px;
  }
  .tabs button.active {
    background: var(--select);
  }
  .search {
    display: flex;
    gap: 4px;
    padding: 6px;
    border-bottom: 1px solid var(--border);
  }
  .search input {
    flex: 1;
    min-width: 0;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .libs {
    overflow: auto;
    flex: 1;
    padding: 2px 0;
  }
  .row {
    display: flex;
    align-items: center;
    width: 100%;
    border: none;
    border-radius: 0;
    background: none;
    padding: 0 6px;
    text-align: left;
    gap: 4px;
    min-height: 20px;
  }
  .row:hover {
    background: var(--hover);
  }
  .row.sel {
    background: var(--select);
  }
  .row button {
    border: none;
    background: none;
    padding: 0;
  }
  .twisty {
    width: 14px;
    color: var(--muted);
  }
  .lib .label {
    flex: 1;
    text-align: left;
    display: flex;
    gap: 6px;
    align-items: center;
    font-weight: 600;
  }
  .item {
    padding-left: 26px;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .tag {
    font-size: 10px;
    border: 1px solid var(--border);
    border-radius: 3px;
    padding: 0 3px;
    font-weight: normal;
  }
  .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    display: inline-block;
    margin-left: auto;
  }
  .dot.error {
    background: var(--error);
  }
  .dot.warning {
    background: var(--warning);
  }
  .empty {
    padding: 10px;
  }
  .center {
    min-height: 0;
    min-width: 0;
  }
  .placeholder {
    height: 100%;
    display: grid;
    place-items: center;
  }
  h3 {
    margin: 0 0 6px;
    font-size: 13px;
    word-break: break-all;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    margin-bottom: 8px;
  }
  table {
    width: 100%;
    border-collapse: collapse;
  }
  th {
    text-align: left;
    font-weight: normal;
    color: var(--muted);
    vertical-align: top;
    padding: 2px 8px 2px 0;
    width: 38%;
  }
  td {
    padding: 2px 0;
    vertical-align: top;
  }
  .wrap {
    word-break: break-all;
  }
  details {
    margin-top: 8px;
  }
  .problems {
    margin-bottom: 8px;
    display: grid;
    gap: 4px;
  }
  .problem {
    display: flex;
    gap: 8px;
    align-items: center;
    border-left: 3px solid var(--info);
    padding: 2px 6px;
    background: var(--panel-alt);
  }
  .problem.error {
    border-color: var(--error);
  }
  .problem.warning {
    border-color: var(--warning);
  }
  .drawer {
    max-height: 35vh;
    display: flex;
    flex-direction: column;
    background: var(--panel);
    border-top: 1px solid var(--border);
  }
  .drawer header {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 4px 10px;
    border-bottom: 1px solid var(--border);
  }
  .drawer ul {
    overflow: auto;
    padding: 4px 10px;
    display: grid;
    gap: 3px;
  }
  .sev {
    width: 56px;
    color: var(--muted);
    text-transform: uppercase;
    font-size: 10px;
  }
  .link {
    border: none;
    background: none;
    padding: 0;
    text-align: left;
    flex: 1;
    white-space: normal;
  }
  .link:hover:not(:disabled) {
    text-decoration: underline;
    background: none;
  }
  .link:disabled {
    opacity: 1;
  }
  .toasts {
    position: fixed;
    right: 12px;
    bottom: 12px;
    display: grid;
    gap: 6px;
    z-index: 30;
    max-width: 420px;
  }
  .toast {
    background: var(--panel);
    border: 1px solid var(--border);
    border-left: 4px solid var(--ok);
    padding: 6px 10px;
    box-shadow: 0 4px 14px rgb(0 0 0 / 0.2);
  }
  .toast.warn {
    border-left-color: var(--warning);
  }
  .toast.error {
    border-left-color: var(--error);
  }
</style>
