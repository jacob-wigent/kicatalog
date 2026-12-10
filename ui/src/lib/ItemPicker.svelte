<script lang="ts" module>
  /** KiCad footprint filter match: "R_*" matches the name, "Lib:R_*" the full id. */
  export function matchesFilters(filters: string[], lib: string, name: string): boolean {
    if (filters.length === 0) return true;
    return filters.some((f) => {
      const target = f.includes(':') ? `${lib}:${name}` : name;
      const re = new RegExp('^' + f.replace(/[.+^${}()|[\]\\]/g, '\\$&').replace(/\*/g, '.*').replace(/\?/g, '.') + '$', 'i');
      return re.test(target);
    });
  }
</script>

<script lang="ts">
  import type { FootprintEntry, Kind, SymbolEntry } from './api';
  import Preview from './Preview.svelte';

  type Item = SymbolEntry | FootprintEntry;
  let {
    kind,
    items,
    current,
    filters = [],
    onpick,
    onclose,
  }: {
    kind: Kind;
    items: Item[];
    current: string | null;
    filters?: string[];
    onpick: (uid: string) => void;
    onclose: () => void;
  } = $props();

  let query = $state('');
  // svelte-ignore state_referenced_locally
  let useFilters = $state(filters.length > 0);
  // svelte-ignore state_referenced_locally
  let selected: Item | null = $state(items.find((i) => i.uid === current) ?? null);

  let terms = $derived(query.toLowerCase().split(/\s+/).filter(Boolean));
  let shown = $derived(
    items
      .filter((i) => !useFilters || matchesFilters(filters, i.lib, i.name))
      .filter((i) => {
        const hay = `${i.lib}:${i.name} ${i.description} ${'keywords' in i ? i.keywords : i.tags}`.toLowerCase();
        return terms.every((t) => hay.includes(t));
      })
      .sort((a, b) => `${a.lib}:${a.name}`.localeCompare(`${b.lib}:${b.name}`)),
  );

  function pick(i: Item | null) {
    if (i?.uid) onpick(i.uid);
  }
</script>

<div class="backdrop" role="presentation" onkeydown={(e) => e.key === 'Escape' && onclose()}>
  <div class="dialog">
    <header>
      <h2>Choose a {kind}</h2>
      {#if filters.length}
        <label title={filters.join(' ')}><input type="checkbox" bind:checked={useFilters} /> Only footprints matching the symbol's filters</label>
      {/if}
      <button onclick={onclose}>Cancel</button>
    </header>
    <div class="body">
      <div class="list">
        <!-- svelte-ignore a11y_autofocus -->
        <input placeholder="Search {kind}s in your library" bind:value={query} autofocus />
        <ul>
          {#each shown as it (it.lib + ':' + it.name)}
            <li>
              <button class:sel={selected === it} class:cur={it.uid === current} onclick={() => (selected = it)} ondblclick={() => pick(it)}>
                <span class="muted">{it.lib}:</span>{it.name}
                {#if !it.uid}<span class="warn">no id</span>{/if}
              </button>
            </li>
          {:else}
            <li class="muted empty">
              No matching {kind}s.{#if useFilters} Untick the filter option to see all.{/if} Import more from KiCad's libraries in the Library view.
            </li>
          {/each}
        </ul>
      </div>
      <div class="detail">
        {#if selected}
          <Preview source="repo" {kind} lib={selected.lib} name={selected.name} units={'unit_count' in selected ? selected.unit_count : 1} />
          <div class="meta">
            <div class="mono"><b>{selected.lib}:{selected.name}</b></div>
            <div>{selected.description}</div>
            {#if 'pin_count' in selected}
              <div class="muted">{selected.pin_count} pins · filters: {selected.fp_filters.join(' ') || 'none'}</div>
            {:else}
              <div class="muted">{selected.pad_count} pads ({selected.pad_names.join(', ')})</div>
            {/if}
            {#if !selected.uid}<div class="warn">This item has no id yet. Use Health → Assign all missing ids first.</div>{/if}
          </div>
        {:else}
          <div class="placeholder muted">Select a {kind} to preview it.</div>
        {/if}
      </div>
    </div>
    <footer>
      <button class="primary" disabled={!selected?.uid} onclick={() => pick(selected)}>Use this {kind}</button>
    </footer>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgb(0 0 0 / 0.35);
    display: grid;
    place-items: center;
    z-index: 15;
  }
  .dialog {
    width: min(1000px, 94vw);
    height: min(680px, 90vh);
    display: grid;
    grid-template-rows: auto 1fr auto;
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
  }
  header {
    border-bottom: 1px solid var(--border);
  }
  footer {
    border-top: 1px solid var(--border);
    justify-content: flex-end;
  }
  h2 {
    font-size: 13px;
    margin: 0;
    flex: 1;
  }
  .body {
    display: grid;
    grid-template-columns: 360px 1fr;
    min-height: 0;
  }
  .list {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 8px;
    border-right: 1px solid var(--border);
    min-height: 0;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    overflow: auto;
    flex: 1;
  }
  li button {
    display: flex;
    gap: 4px;
    width: 100%;
    text-align: left;
    border: none;
    background: none;
    border-radius: 0;
    padding: 1px 4px;
  }
  li button:hover {
    background: var(--hover);
  }
  li button.sel {
    background: var(--select);
  }
  li button.cur {
    font-weight: 600;
  }
  .empty {
    padding: 8px;
  }
  .warn {
    color: var(--warning);
    margin-left: auto;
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
  .placeholder {
    display: grid;
    place-items: center;
  }
</style>
