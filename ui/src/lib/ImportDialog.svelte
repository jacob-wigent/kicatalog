<script lang="ts">
  import { api, type Kind, type LibraryEntry, type OpResult, type StockItem } from './api';
  import Preview from './Preview.svelte';

  let {
    initialKind,
    libraries,
    onimported,
    onclose,
  }: {
    initialKind: Kind;
    libraries: LibraryEntry[];
    onimported: (r: OpResult, kind: Kind, lib: string, name: string) => void;
    onclose: () => void;
  } = $props();

  // svelte-ignore state_referenced_locally
  let kind: Kind = $state(initialKind);
  let query = $state('');
  let items: StockItem[] = $state([]);
  let total = $state(0);
  let selected = $state<StockItem | null>(null);
  let info = $state<Record<string, unknown> | null>(null);
  let dest = $state('');
  let copyModels = $state(true);
  let busy = $state(false);
  let error = $state('');

  let targets = $derived(libraries.filter((l) => l.kind === kind && l.format !== 'single_file').map((l) => l.name));
  $effect(() => {
    if (!targets.includes(dest)) dest = targets[0] ?? '';
  });

  let timer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => {
    const q = query;
    const k = kind;
    clearTimeout(timer);
    timer = setTimeout(async () => {
      try {
        const r = await api.stockSearch(k, q);
        items = r.items;
        total = r.total;
        error = '';
      } catch (e) {
        error = (e as Error).message;
      }
    }, 150);
  });

  async function select(item: StockItem) {
    selected = item;
    info = null;
    try {
      info = (await api.stockItem(kind, item.lib, item.name)).info;
    } catch (e) {
      error = (e as Error).message;
    }
  }

  async function doImport() {
    if (!selected || !dest) return;
    busy = true;
    error = '';
    try {
      const body =
        kind === 'symbol'
          ? { op: 'import_symbol', lib: selected.lib, name: selected.name, dst_lib: dest }
          : { op: 'import_footprint', lib: selected.lib, name: selected.name, dst_lib: dest, copy_models: copyModels };
      const r = await api.op(body);
      onimported(r, kind, dest, selected.name);
    } catch (e) {
      error = (e as Error).message;
    } finally {
      busy = false;
    }
  }

  const text = (k: string) => (info?.[k] as string | undefined) || '';
</script>

<div class="backdrop" role="presentation" onkeydown={(e) => e.key === 'Escape' && onclose()}>
  <div class="dialog">
    <header>
      <h2>Import from KiCad libraries</h2>
      <div class="tabs">
        <button class:active={kind === 'symbol'} onclick={() => ((kind = 'symbol'), (selected = null))}>Symbols</button>
        <button class:active={kind === 'footprint'} onclick={() => ((kind = 'footprint'), (selected = null))}>Footprints</button>
      </div>
      <button onclick={onclose}>Close</button>
    </header>
    <div class="body">
      <div class="list">
        <!-- svelte-ignore a11y_autofocus -->
        <input placeholder="Search, e.g. device r_small or 0603 resistor_smd" bind:value={query} autofocus />
        <div class="muted count">{total} match{total === 1 ? '' : 'es'}{total > items.length ? `, showing ${items.length}` : ''}</div>
        <ul>
          {#each items as it (it.lib + ':' + it.name)}
            <li>
              <button class:sel={selected === it} onclick={() => select(it)} ondblclick={doImport}>
                <span class="muted">{it.lib}:</span>{it.name}
              </button>
            </li>
          {/each}
        </ul>
      </div>
      <div class="detail">
        {#if selected}
          <Preview source="stock" {kind} lib={selected.lib} name={selected.name} units={Number(info?.unit_count ?? 1)} />
          <div class="meta">
            <div class="title mono">{selected.lib}:{selected.name}</div>
            <div>{text('description')}</div>
            {#if kind === 'symbol' && info}
              <div class="muted">
                {info.pin_count} pins, {info.unit_count} unit(s){info.extends ? `, derived from ${info.extends} (imported too)` : ''}
              </div>
            {:else if info}
              <div class="muted">{info.pad_count} pads; {(info.models as string[]).length} 3D model(s)</div>
            {/if}
          </div>
        {:else}
          <div class="placeholder muted">Select an item to preview it.</div>
        {/if}
      </div>
    </div>
    <footer>
      {#if error}<span class="error">{error}</span>{/if}
      <label>
        Into
        <select bind:value={dest}>
          {#each targets as t (t)}<option value={t}>{t}</option>{/each}
        </select>
      </label>
      {#if kind === 'footprint'}
        <label><input type="checkbox" bind:checked={copyModels} /> Copy 3D models into the library</label>
      {/if}
      <button class="primary" disabled={!selected || !dest || busy} onclick={doImport}>Import</button>
    </footer>
    {#if targets.length === 0}
      <div class="hint muted">Create a {kind} library first to import into.</div>
    {/if}
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgb(0 0 0 / 0.35);
    display: grid;
    place-items: center;
    z-index: 10;
  }
  .dialog {
    width: min(1100px, 94vw);
    height: min(720px, 90vh);
    display: grid;
    grid-template-rows: auto 1fr auto auto;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: 4px;
    box-shadow: 0 8px 30px rgb(0 0 0 / 0.25);
  }
  header,
  footer {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 12px;
    border-bottom: 1px solid var(--border);
  }
  footer {
    border-bottom: none;
    border-top: 1px solid var(--border);
    justify-content: flex-end;
  }
  h2 {
    font-size: 13px;
    margin: 0;
    flex: 1;
  }
  .tabs button.active {
    background: var(--select);
  }
  .body {
    display: grid;
    grid-template-columns: 380px 1fr;
    min-height: 0;
  }
  .list {
    display: flex;
    flex-direction: column;
    border-right: 1px solid var(--border);
    min-height: 0;
    padding: 8px;
    gap: 4px;
  }
  .count {
    font-size: 11px;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    overflow: auto;
    flex: 1;
  }
  li button {
    display: block;
    width: 100%;
    text-align: left;
    border: none;
    background: none;
    border-radius: 0;
    padding: 1px 4px;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  li button:hover {
    background: var(--hover);
  }
  li button.sel {
    background: var(--select);
  }
  .detail {
    display: grid;
    grid-template-rows: 1fr auto;
    min-height: 0;
  }
  .meta {
    padding: 8px 12px;
    border-top: 1px solid var(--border);
  }
  .title {
    font-weight: 600;
  }
  .placeholder {
    display: grid;
    place-items: center;
  }
  .error {
    color: var(--error);
    margin-right: auto;
  }
  .hint {
    padding: 0 12px 8px;
    text-align: right;
  }
</style>
