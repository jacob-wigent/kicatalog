<script lang="ts">
  import { untrack } from 'svelte';
  import { api, type FootprintEntry, type Index, type OpResult, type PartEntry, type PartInput, type PartIssue, type PartPreview, type SymbolEntry, type Usage } from './api';
  import Dialog, { type DialogSpec } from './Dialog.svelte';
  import ItemPicker from './ItemPicker.svelte';
  import Preview from './Preview.svelte';

  let {
    index,
    version,
    runOp,
    toast,
    selectedId = $bindable(null),
  }: {
    index: Index;
    version: number;
    runOp: (body: Record<string, unknown>) => Promise<OpResult>;
    toast: (text: string, tone?: 'ok' | 'warn' | 'error') => void;
    selectedId: string | null;
  } = $props();

  let query = $state('');
  let selectedType = $state<string | null>(null);
  let draft = $state<PartInput | null>(null);
  let baseline = $state('');
  let preview = $state<PartPreview | null>(null);
  let picking = $state<'symbol' | 'footprint' | null>(null);
  let dialog = $state<DialogSpec | null>(null);
  let busy = $state(false);
  let sortKey = $state('mpn');
  let sortAsc = $state(true);
  let usage = $state<Usage>({});

  // Which known KiCad projects use each part (refreshed after every change).
  $effect(() => {
    void version;
    api.usage().then((u) => (usage = u)).catch(() => {});
  });

  let reg = $derived(index.registry);
  let typeKeys = $derived(Object.keys(reg.types));
  const typeLabel = (t: string) => reg.types[t]?.label || t;

  // ------------------------------------------------------------ tree and filtering

  let terms = $derived(query.toLowerCase().split(/\s+/).filter(Boolean));
  const hay = (p: PartEntry) =>
    `${p.mpn} ${p.manufacturer} ${p.generated.description} ${p.generated.keywords}`.toLowerCase();
  let partsByType = $derived.by(() => {
    const m = new Map<string, PartEntry[]>();
    for (const p of index.parts) {
      if (terms.length && !terms.every((t) => hay(p).includes(t))) continue;
      m.set(p.type, [...(m.get(p.type) ?? []), p]);
    }
    for (const l of m.values()) l.sort((a, b) => a.mpn.localeCompare(b.mpn));
    return m;
  });
  const worst = (p: PartEntry) =>
    p.issues.some((i) => i.severity === 'error') ? 'error' : p.issues.some((i) => i.severity === 'warning') ? 'warning' : null;

  // ------------------------------------------------------------ selection and drafts

  function toDraft(p: PartEntry): PartInput {
    return {
      id: p.id,
      type: p.type,
      mpn: p.mpn,
      manufacturer: p.manufacturer,
      datasheet: p.datasheet,
      symbol: p.symbol,
      footprint: p.footprint,
      value: p.value ?? '',
      description: p.description ?? '',
      keywords: p.keywords,
      params: Object.fromEntries(Object.entries(p.params).map(([k, v]) => [k, p.generated.inputs[k] ?? String(v)])),
    };
  }
  const emptyDraft = (type: string): PartInput => ({
    type,
    mpn: '',
    manufacturer: '',
    datasheet: '',
    symbol: null,
    footprint: null,
    value: '',
    description: '',
    keywords: '',
    params: {},
  });

  let dirty = $derived(draft !== null && JSON.stringify(draft) !== baseline);
  const okToLeave = () => !dirty || confirm('Discard unsaved changes to this part?');

  function load(p: PartEntry) {
    draft = toDraft(p);
    baseline = JSON.stringify(draft);
    selectedType = p.type;
  }
  function selectPart(p: PartEntry) {
    if (p.id === selectedId || !okToLeave()) return;
    selectedId = p.id;
    load(p);
  }
  function selectType(t: string) {
    if (!okToLeave()) return;
    selectedType = t;
    selectedId = null;
    draft = null;
  }
  function startNew() {
    if (!okToLeave()) return;
    const t = selectedType ?? typeKeys[0];
    selectedId = null;
    draft = emptyDraft(t);
    baseline = '';
    selectedType = t;
  }

  // Load a part selected from outside (deep link, "used by" link).
  $effect(() => {
    const id = selectedId;
    const parts = index.parts;
    untrack(() => {
      if (id && draft?.id !== id) {
        const p = parts.find((x) => x.id === id);
        if (p) load(p);
      }
    });
  });

  // Live preview: issues, generated text and the KiCad record, from the server.
  let timer: ReturnType<typeof setTimeout> | undefined;
  let seq = 0;
  $effect(() => {
    const snapshot = draft ? JSON.stringify(draft) : null;
    void version;
    clearTimeout(timer);
    if (!snapshot) {
      preview = null;
      return;
    }
    timer = setTimeout(async () => {
      const mine = ++seq;
      try {
        const r = await api.partPreview(JSON.parse(snapshot));
        if (mine === seq) preview = r;
      } catch (e) {
        toast((e as Error).message, 'error');
      }
    }, 200);
  });

  const issuesFor = (field: string): PartIssue[] => preview?.issues.filter((i) => i.field === field) ?? [];
  let errorCount = $derived(preview?.issues.filter((i) => i.severity === 'error').length ?? 0);
  let generalIssues = $derived(
    preview?.issues.filter((i) => !['type', 'mpn', 'manufacturer', 'symbol', 'footprint'].includes(i.field) && !i.field.startsWith('params.')) ?? [],
  );

  // ------------------------------------------------------------ form helpers

  let formParams = $derived.by(() => {
    if (!draft) return [];
    const t = reg.types[draft.type];
    const keys = [...reg.common.params, ...(t?.params ?? []).filter((p) => !reg.common.params.includes(p))];
    return keys.filter((k) => {
      const cond = t?.only_if?.[k];
      return !cond || Object.entries(cond).every(([other, want]) => (draft!.params[other] ?? '').toLowerCase() === want.toLowerCase());
    });
  });
  const isRequired = (k: string) =>
    !!draft && (reg.common.required.includes(k) || (reg.types[draft.type]?.required ?? []).includes(k));
  let extraParams = $derived(draft ? Object.keys(draft.params).filter((k) => !formParams.includes(k) && draft!.params[k] !== '') : []);

  let symbol = $derived(draft?.symbol ? index.symbols.find((s) => s.uid === draft!.symbol) : undefined);
  let footprint = $derived(draft?.footprint ? index.footprints.find((f) => f.uid === draft!.footprint) : undefined);

  function pick(uid: string) {
    if (!draft || !picking) return;
    draft[picking] = uid;
    picking = null;
  }

  // ------------------------------------------------------------ actions

  async function save() {
    if (!draft) return;
    busy = true;
    const mpn = draft.mpn.trim().toLowerCase();
    try {
      await runOp({ op: 'save_part', part: $state.snapshot(draft) });
      const p = index.parts.find((x) => x.mpn.toLowerCase() === mpn);
      if (p) {
        selectedId = p.id;
        load(p);
      }
    } catch (e) {
      toast((e as Error).message, 'error');
    } finally {
      busy = false;
    }
  }

  function duplicate() {
    if (!draft) return;
    const copy = $state.snapshot(draft) as PartInput;
    delete copy.id;
    copy.mpn = '';
    selectedId = null;
    draft = copy;
    baseline = '';
    toast('Copy created: enter the new MPN and save');
  }

  function revert() {
    const p = index.parts.find((x) => x.id === draft?.id);
    if (p) load(p);
    else draft = null;
  }

  function remove() {
    const p = index.parts.find((x) => x.id === draft?.id);
    if (!p) return;
    dialog = {
      title: `Delete part ${p.mpn}?`,
      message: 'The part file is removed and the change committed (recoverable from git history). Placed copies in schematics keep their fields.',
      fields: [],
      confirm: 'Delete',
      danger: true,
      run: async () => {
        await runOp({ op: 'delete_part', id: p.id });
        selectedId = null;
        draft = null;
      },
    };
  }

  // ------------------------------------------------------------ table

  let tableParts = $derived(selectedType ? (partsByType.get(selectedType) ?? []) : []);
  let columns = $derived(selectedType ? ['mpn', 'value', 'manufacturer', ...reg.common.params, ...(reg.types[selectedType]?.params ?? [])] : []);
  const colLabel = (c: string) => (c === 'mpn' ? 'MPN' : c === 'value' ? 'Value' : c === 'manufacturer' ? 'Manufacturer' : (reg.params[c]?.label ?? c));
  const cell = (p: PartEntry, c: string) =>
    c === 'mpn' ? p.mpn : c === 'value' ? p.generated.value : c === 'manufacturer' ? p.manufacturer : (p.generated.params[c] ?? '');
  let sorted = $derived(
    [...tableParts].sort((a, b) => {
      const av = a.params[sortKey];
      const bv = b.params[sortKey];
      const r =
        typeof av === 'number' && typeof bv === 'number' ? av - bv : cell(a, sortKey).localeCompare(cell(b, sortKey), undefined, { numeric: true });
      return sortAsc ? r : -r;
    }),
  );
  function sortBy(c: string) {
    if (sortKey === c) sortAsc = !sortAsc;
    else {
      sortKey = c;
      sortAsc = true;
    }
  }
</script>

<main class="panes">
  <aside class="tree">
    <div class="search">
      <input placeholder="Search MPN, manufacturer, values (e.g. 10k 0603)" bind:value={query} />
      <button class="primary" onclick={startNew} disabled={typeKeys.length === 0}>+ Part</button>
    </div>
    <ul class="types">
      {#each typeKeys as t (t)}
        {@const list = partsByType.get(t) ?? []}
        {#if !terms.length || list.length}
          <li>
            <button class="row type" class:sel={selectedType === t && !draft} onclick={() => selectType(t)}>
              {typeLabel(t)} <span class="muted">{list.length}</span>
            </button>
            <ul>
              {#each list as p (p.id)}
                {@const w = worst(p)}
                <li>
                  <button class="row part" class:sel={draft?.id === p.id} onclick={() => selectPart(p)}>
                    <span class="mpn">{p.mpn}</span>
                    <span class="muted val">{p.generated.value !== p.mpn ? p.generated.value : ''}</span>
                    {#if w}<span class="dot {w}"></span>{/if}
                  </button>
                </li>
              {/each}
            </ul>
          </li>
        {/if}
      {/each}
      {#if index.parts.length === 0}
        <li class="empty muted">No parts yet. Import a symbol and footprint in the Library view, then create a part with “+ Part”.</li>
      {/if}
    </ul>
  </aside>

  <section class="center">
    {#if draft}
      <div class="previews">
        {#if symbol}
          <Preview source="repo" kind="symbol" lib={symbol.lib} name={symbol.name} units={symbol.unit_count} {version} />
        {:else}
          <div class="placeholder sch muted">Choose a symbol</div>
        {/if}
        {#if footprint}
          <Preview source="repo" kind="footprint" lib={footprint.lib} name={footprint.name} {version} />
        {:else}
          <div class="placeholder pcb muted">Choose a footprint</div>
        {/if}
      </div>
    {:else if selectedType}
      <div class="table-wrap">
        <table class="grid">
          <thead>
            <tr>
              {#each columns as c (c)}
                <th>
                  <button onclick={() => sortBy(c)}>{colLabel(c)}{sortKey === c ? (sortAsc ? ' ▲' : ' ▼') : ''}</button>
                </th>
              {/each}
            </tr>
          </thead>
          <tbody>
            {#each sorted as p (p.id)}
              <tr onclick={() => selectPart(p)} class:bad={worst(p) === 'error'}>
                {#each columns as c (c)}<td class:mono={c === 'mpn'}>{cell(p, c)}</td>{/each}
              </tr>
            {:else}
              <tr><td class="muted" colspan={columns.length}>No {typeLabel(selectedType).toLowerCase()} yet.</td></tr>
            {/each}
          </tbody>
        </table>
      </div>
    {:else}
      <div class="placeholder muted">
        {index.parts.length} parts. Select a part type to browse it as a table, or a part to edit it.
      </div>
    {/if}
  </section>

  <aside class="props">
    {#if draft}
      {@const d = draft}
      <div class="head">
        <h3>{d.id ? d.mpn || '(no MPN)' : 'New part'}{dirty ? ' •' : ''}</h3>
        <div class="actions">
          <button class="primary" onclick={save} disabled={busy || !dirty || errorCount > 0} title={errorCount ? 'Fix the errors first' : ''}>Save</button>
          {#if d.id}
            <button onclick={revert} disabled={!dirty}>Revert</button>
            <button onclick={duplicate}>Duplicate</button>
            <button class="danger" onclick={remove}>Delete</button>
          {:else}
            <button onclick={() => ((draft = null), (baseline = ''))}>Cancel</button>
          {/if}
        </div>
      </div>

      {#if d.id}
        <div class="usage muted">
          Used in:
          {#each usage[d.id] ?? [] as u (u.path)}
            <span title={u.path}><b>{u.project}</b> ({u.references.join(', ')})</span>
          {:else}
            no known project{Object.keys(usage).length ? '' : ' (add projects under KiCad… → Projects)'}
          {/each}
        </div>
      {/if}
      {#each generalIssues as i (i.message)}<div class="issue {i.severity}">{i.message}</div>{/each}

      <div class="form">
        <label class="f">
          <span>Type</span>
          <select bind:value={d.type}>
            {#each typeKeys as t (t)}<option value={t}>{typeLabel(t)}</option>{/each}
          </select>
        </label>
        <label class="f" class:err={issuesFor('mpn').length}>
          <span>MPN *</span>
          <input class="mono" bind:value={d.mpn} placeholder="Manufacturer part number" />
        </label>
        {#each issuesFor('mpn') as i (i.message)}<div class="msg {i.severity}">{i.message}</div>{/each}
        <label class="f" class:err={issuesFor('manufacturer').length}>
          <span>Manufacturer *</span>
          <input bind:value={d.manufacturer} />
        </label>
        <label class="f"><span>Datasheet</span><input bind:value={d.datasheet} placeholder="https://…" /></label>

        <div class="f" class:err={issuesFor('symbol').some((i) => i.severity === 'error')}>
          <span>Symbol *</span>
          <div class="link">
            <span class="mono ref">{preview?.symbol_ref ?? (d.symbol ? 'missing' : '—')}</span>
            <button onclick={() => (picking = 'symbol')}>Choose…</button>
          </div>
        </div>
        {#each issuesFor('symbol') as i (i.message)}<div class="msg {i.severity}">{i.message}</div>{/each}
        <div class="f" class:err={issuesFor('footprint').some((i) => i.severity === 'error')}>
          <span>Footprint *</span>
          <div class="link">
            <span class="mono ref">{preview?.footprint_ref ?? (d.footprint ? 'missing' : '—')}</span>
            <button onclick={() => (picking = 'footprint')}>Choose…</button>
          </div>
        </div>
        {#each issuesFor('footprint') as i (i.message)}<div class="msg {i.severity}">{i.message}</div>{/each}

        <h4>Parameters</h4>
        {#each formParams as k (k)}
          {@const def = reg.params[k]}
          {@const iss = issuesFor(`params.${k}`)}
          <label class="f" class:err={iss.some((i) => i.severity === 'error')} title={def?.description ?? ''}>
            <span>{def?.label ?? k}{isRequired(k) ? ' *' : ''}</span>
            {#if def?.type === 'enum'}
              <select bind:value={d.params[k]}>
                <option value="">—</option>
                {#each def.values ?? [] as v (v)}<option value={v}>{v}</option>{/each}
              </select>
            {:else if def?.type === 'bool'}
              <select bind:value={d.params[k]}>
                <option value="">—</option>
                <option value="yes">yes</option>
                <option value="no">no</option>
              </select>
            {:else}
              <div class="unit-input">
                <input bind:value={d.params[k]} placeholder={def?.type === 'number' ? `e.g. ${def.unit === 'ohm' ? '4k7' : def.unit === 'F' ? '100n' : '1.5'}` : ''} />
                {#if def?.unit_symbol && !d.params[k]}<span class="muted">{def.unit_symbol}</span>{/if}
              </div>
            {/if}
          </label>
          {#each iss as i (i.message)}<div class="msg {i.severity}">{i.message}</div>{/each}
        {/each}
        {#each extraParams as k (k)}
          <label class="f err">
            <span class="mono">{k}</span>
            <div class="unit-input">
              <input bind:value={d.params[k]} />
              <button title="Remove" onclick={() => delete d.params[k]}>×</button>
            </div>
          </label>
          {#each issuesFor(`params.${k}`) as i (i.message)}<div class="msg {i.severity}">{i.message}</div>{/each}
        {/each}

        <h4>Generated text</h4>
        <label class="f">
          <span>Value</span>
          <input bind:value={d.value} placeholder={preview?.generated.value ?? ''} />
        </label>
        <label class="f">
          <span>Description</span>
          <input bind:value={d.description} placeholder={preview?.generated.description ?? ''} />
        </label>
        <label class="f">
          <span>Keywords</span>
          <input bind:value={d.keywords} placeholder="extra search words" />
        </label>
        <p class="muted hint">Leave Value and Description empty to use the generated text shown in grey.</p>
      </div>

      <details class="kicad" open>
        <summary>What KiCad receives</summary>
        {#if preview?.record}
          {@const r = preview.record}
          <table class="kv">
            <tbody>
              <tr><th>Chooser name</th><td class="mono">{r.name}</td></tr>
              <tr><th>Symbol</th><td class="mono">{r.symbolIdStr}</td></tr>
              <tr><th>Description</th><td>{r.description}</td></tr>
              {#each Object.entries(r.fields) as [name, f] (name)}
                <tr><th class="mono">{name}</th><td>{f.value}{#if f.visible === 'True'} <span class="tag">visible</span>{/if}</td></tr>
              {/each}
            </tbody>
          </table>
        {:else}
          <p class="muted">Not sent to KiCad until the errors above are fixed.</p>
        {/if}
      </details>
    {:else}
      <div class="placeholder muted">
        <div>
          <p>Select a part to edit it, or create one.</p>
          <p><a href={api.httplibUrl} download>Download the .kicad_httplib file</a> to add this library to KiCad.</p>
        </div>
      </div>
    {/if}
  </aside>
</main>

{#if picking && draft}
  <ItemPicker
    kind={picking}
    items={picking === 'symbol' ? (index.symbols as (SymbolEntry | FootprintEntry)[]) : index.footprints}
    current={picking === 'symbol' ? draft.symbol : draft.footprint}
    filters={picking === 'footprint' ? (symbol?.fp_filters ?? []) : []}
    onpick={pick}
    onclose={() => (picking = null)}
  />
{/if}
{#if dialog}
  <Dialog spec={dialog} onclose={() => (dialog = null)} />
{/if}

<style>
  .panes {
    display: grid;
    grid-template-columns: minmax(240px, 20%) 1fr minmax(340px, 30%);
    min-height: 0;
    flex: 1;
  }
  .tree,
  .props {
    background: var(--panel);
    min-height: 0;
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
  .types {
    overflow: auto;
    flex: 1;
    padding: 2px 0;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 6px;
    width: 100%;
    border: none;
    border-radius: 0;
    background: none;
    padding: 0 8px;
    min-height: 20px;
    text-align: left;
  }
  .row:hover {
    background: var(--hover);
  }
  .row.sel {
    background: var(--select);
  }
  .type {
    font-weight: 600;
  }
  .part {
    padding-left: 20px;
  }
  .mpn {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .val {
    margin-left: auto;
  }
  .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    flex: none;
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
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    display: flex;
    flex-direction: column;
  }
  .previews {
    display: grid;
    grid-template-rows: minmax(0, 1fr) minmax(0, 1fr);
    flex: 1;
    min-height: 0;
    gap: 1px;
    background: var(--border);
  }
  .placeholder {
    height: 100%;
    display: grid;
    place-items: center;
    text-align: center;
  }
  .placeholder.sch {
    background: var(--sch-canvas);
  }
  .placeholder.pcb {
    background: var(--pcb-canvas);
  }
  .table-wrap {
    overflow: auto;
    height: 100%;
    background: var(--panel);
  }
  .grid {
    border-collapse: collapse;
    width: 100%;
  }
  .grid th {
    position: sticky;
    top: 0;
    background: var(--panel-alt);
    border-bottom: 1px solid var(--border);
    text-align: left;
    padding: 0;
  }
  .grid th button {
    border: none;
    background: none;
    border-radius: 0;
    width: 100%;
    text-align: left;
    padding: 4px 8px;
    font-weight: 600;
  }
  .grid td {
    padding: 2px 8px;
    border-bottom: 1px solid var(--border);
    white-space: nowrap;
  }
  .grid tbody tr {
    cursor: pointer;
  }
  .grid tbody tr:hover {
    background: var(--hover);
  }
  .grid tr.bad td:first-child {
    box-shadow: inset 3px 0 var(--error);
  }
  .head {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-bottom: 8px;
  }
  h3 {
    margin: 0;
    font-size: 13px;
    word-break: break-all;
  }
  h4 {
    margin: 12px 0 4px;
    font-size: 11px;
    text-transform: uppercase;
    color: var(--muted);
    letter-spacing: 0.04em;
  }
  .actions {
    display: flex;
    gap: 4px;
    flex-wrap: wrap;
  }
  .form {
    display: grid;
    gap: 4px;
  }
  .f {
    display: grid;
    grid-template-columns: 120px 1fr;
    align-items: center;
    gap: 6px;
  }
  .f > span {
    color: var(--muted);
  }
  .f.err > span {
    color: var(--error);
  }
  .f.err input,
  .f.err select {
    border-color: var(--error);
  }
  .link,
  .unit-input {
    display: flex;
    gap: 4px;
    align-items: center;
    min-width: 0;
  }
  .link .ref {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .unit-input input {
    flex: 1;
    min-width: 0;
  }
  .msg {
    margin: -2px 0 2px 126px;
    font-size: 11px;
  }
  .msg.error,
  .issue.error {
    color: var(--error);
  }
  .msg.warning,
  .issue.warning {
    color: var(--warning);
  }
  .issue {
    margin-bottom: 4px;
  }
  .usage {
    margin-bottom: 6px;
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }
  .hint {
    font-size: 11px;
    margin: 2px 0 0;
  }
  .kicad {
    margin-top: 12px;
    border-top: 1px solid var(--border);
    padding-top: 6px;
  }
  .kv {
    width: 100%;
    border-collapse: collapse;
    margin-top: 4px;
  }
  .kv th {
    text-align: left;
    font-weight: normal;
    color: var(--muted);
    width: 40%;
    padding: 1px 8px 1px 0;
    vertical-align: top;
  }
  .kv td {
    word-break: break-word;
  }
  .tag {
    font-size: 10px;
    border: 1px solid var(--border);
    border-radius: 3px;
    padding: 0 3px;
  }
</style>
