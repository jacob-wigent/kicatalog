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
    onimported: (r: OpResult, kind: Kind, lib: string, name: string | undefined) => void;
    onclose: () => void;
  } = $props();

  // svelte-ignore state_referenced_locally
  let kind: Kind = $state(initialKind);
  let query = $state('');
  let items: StockItem[] = $state([]);
  let total = $state(0);
  // `selected` is the item being previewed; `picked` is what will be imported.
  let selected = $state<StockItem | null>(null);
  let picked = $state<StockItem[]>([]);
  let anchor = -1;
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

  const key = (it: StockItem) => `${it.lib}:${it.name}`;
  let pickedKeys = $derived(new Set(picked.map(key)));

  function switchKind(k: Kind) {
    kind = k;
    selected = null;
    picked = [];
    anchor = -1;
  }

  // Click selects one item, Ctrl/Cmd-click toggles, Shift-click selects a range.
  function click(item: StockItem, i: number, e: MouseEvent) {
    if (e.shiftKey && anchor >= 0) {
      const [a, z] = anchor < i ? [anchor, i] : [i, anchor];
      const range = items.slice(a, z + 1).filter((it) => !pickedKeys.has(key(it)));
      picked = [...picked, ...range];
    } else if (e.ctrlKey || e.metaKey) {
      toggle(item);
      anchor = i;
    } else {
      picked = [item];
      anchor = i;
    }
    preview(item);
  }

  function toggle(item: StockItem) {
    picked = pickedKeys.has(key(item)) ? picked.filter((p) => key(p) !== key(item)) : [...picked, item];
  }

  function pickAllShown() {
    picked = [...picked, ...items.filter((it) => !pickedKeys.has(key(it)))];
  }

  async function preview(item: StockItem) {
    selected = item;
    info = null;
    try {
      info = (await api.stockItem(kind, item.lib, item.name)).info;
    } catch (e) {
      error = (e as Error).message;
    }
  }

  async function doImport(only?: StockItem) {
    const batch = only ? [only] : picked;
    if (batch.length === 0 || !dest) return;
    busy = true;
    error = '';
    try {
      const r = await api.op({
        op: 'import_items',
        kind,
        items: batch.map((it) => ({ lib: it.lib, name: it.name })),
        dst_lib: dest,
        copy_models: copyModels,
      });
      onimported(r, kind, dest, batch[0].name);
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
        <button class:active={kind === 'symbol'} onclick={() => switchKind('symbol')}>Symbols</button>
        <button class:active={kind === 'footprint'} onclick={() => switchKind('footprint')}>Footprints</button>
      </div>
      <button onclick={onclose}>Close</button>
    </header>
    <div class="body">
      <div class="list">
        <!-- svelte-ignore a11y_autofocus -->
        <input placeholder="Search, e.g. device r_small or 0603 resistor_smd" bind:value={query} autofocus />
        <div class="muted count">
          {total} match{total === 1 ? '' : 'es'}{total > items.length ? `, showing ${items.length}` : ''}
          <span class="spacer"></span>
          <button class="link" onclick={pickAllShown} disabled={items.length === 0}>Select all shown</button>
          {#if picked.length}<button class="link" onclick={() => (picked = [])}>Clear</button>{/if}
        </div>
        <ul>
          {#each items as it, i (key(it))}
            <li>
              <button
                class:sel={pickedKeys.has(key(it))}
                class:cur={selected === it}
                onclick={(e) => click(it, i, e)}
                ondblclick={() => doImport(it)}
              >
                <span class="muted">{it.lib}:</span>{it.name}
              </button>
            </li>
          {/each}
        </ul>
        <div class="muted hint-line">Ctrl/⌘-click or Shift-click to select several; double-click imports one.</div>
      </div>
      <div class="detail">
        {#if selected}
          <Preview source="stock" {kind} lib={selected.lib} name={selected.name} units={Number(info?.unit_count ?? 1)} />
          <div class="meta">
            <div class="title mono">{selected.lib}:{selected.name}</div>
            {#if kind === 'symbol' && /\s/.test(selected.name)}
              <div class="muted">Imported as {selected.name.trim().replace(/\s/g, '_')} (no spaces in symbol names)</div>
            {/if}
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
      <button class="primary" disabled={picked.length === 0 || !dest || busy} onclick={() => doImport()}>
        {busy ? 'Importing…' : picked.length > 1 ? `Import ${picked.length}` : 'Import'}
      </button>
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
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    overflow: auto;
    flex: 1;
  }
  .count {
    font-size: 11px;
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .spacer {
    flex: 1;
  }
  button.link {
    border: none;
    background: none;
    padding: 0;
    color: var(--accent, inherit);
    text-decoration: underline;
    cursor: pointer;
    font-size: 11px;
  }
  .hint-line {
    font-size: 11px;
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
  /* Same behaviour as the library tree: hover tint, and selected rows keep the selection
     colour while hovered (these selectors outrank the global button:hover rule). */
  li button:hover:not(:disabled) {
    background: var(--hover);
  }
  li button.sel,
  li button.sel:hover:not(:disabled) {
    background: var(--select);
  }
  li button.cur {
    font-weight: 600;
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
