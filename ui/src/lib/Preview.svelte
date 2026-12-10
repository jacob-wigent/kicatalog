<script lang="ts">
  import { api, type Kind } from './api';

  let {
    source,
    kind,
    lib,
    name,
    units = 1,
    version = 0,
  }: { source: 'repo' | 'stock'; kind: Kind; lib: string; name: string; units?: number; version?: number } = $props();

  let unit = $state(1);
  let phase: 'loading' | 'ok' | 'error' = $state('loading');
  let error = $state('');

  // Reset to unit 1 when the item changes.
  $effect(() => {
    void lib;
    void name;
    unit = 1;
  });

  let url = $derived(api.previewUrl(source, kind, lib, name, unit, version));
  $effect(() => {
    void url;
    phase = 'loading';
  });

  async function onerror() {
    phase = 'error';
    try {
      const res = await fetch(url);
      error = (await res.json()).error ?? res.statusText;
    } catch {
      error = 'preview failed';
    }
  }
</script>

<div class="preview" class:pcb={kind === 'footprint'}>
  {#key url}
    <img src={url} alt="{lib}:{name}" class:hidden={phase !== 'ok'} onload={() => (phase = 'ok')} {onerror} />
  {/key}
  {#if phase === 'loading'}<div class="overlay">Rendering…</div>{/if}
  {#if phase === 'error'}<div class="overlay err">{error}</div>{/if}
  {#if units > 1}
    <div class="units">
      {#each Array.from({ length: units }, (_, i) => i + 1) as u (u)}
        <button class:active={u === unit} onclick={() => (unit = u)}>Unit {String.fromCharCode(64 + u)}</button>
      {/each}
    </div>
  {/if}
</div>

<style>
  .preview {
    position: relative;
    background: var(--sch-canvas);
    min-height: 0;
    height: 100%;
    display: grid;
    place-items: center;
    overflow: hidden;
  }
  .preview.pcb {
    background: var(--pcb-canvas);
  }
  /* Absolutely positioned so the SVG's intrinsic size never drives the layout. */
  img {
    position: absolute;
    inset: 0;
    margin: auto;
    width: 92%;
    height: 88%;
    object-fit: contain;
  }
  .hidden {
    visibility: hidden;
  }
  .overlay {
    position: absolute;
    color: #777;
  }
  .err {
    color: var(--error);
    max-width: 80%;
    text-align: center;
  }
  .units {
    position: absolute;
    bottom: 8px;
    left: 8px;
    display: flex;
    gap: 4px;
  }
  .units button.active {
    background: var(--select);
  }
</style>
