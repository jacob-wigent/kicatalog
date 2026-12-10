<script lang="ts" module>
  export interface Field {
    key: string;
    label: string;
    value?: string;
    options?: string[];
  }
  export interface DialogSpec {
    title: string;
    message?: string;
    fields: Field[];
    confirm: string;
    danger?: boolean;
    run: (values: Record<string, string>) => Promise<unknown>;
  }
</script>

<script lang="ts">
  let { spec, onclose }: { spec: DialogSpec; onclose: () => void } = $props();
  // The dialog is recreated per spec, so reading the initial values once is intended.
  // svelte-ignore state_referenced_locally
  let values: Record<string, string> = $state(
    Object.fromEntries(spec.fields.map((f) => [f.key, f.value ?? f.options?.[0] ?? ''])),
  );
  let busy = $state(false);
  let error = $state('');

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    error = '';
    try {
      await spec.run(values);
      onclose();
    } catch (err) {
      error = (err as Error).message;
    } finally {
      busy = false;
    }
  }

  function autofocus(node: HTMLElement) {
    node.focus();
    if (node instanceof HTMLInputElement) node.select();
  }
</script>

<div class="backdrop" role="presentation" onkeydown={(e) => e.key === 'Escape' && onclose()}>
  <form class="dialog" onsubmit={submit}>
    <h2>{spec.title}</h2>
    {#if spec.message}<p>{spec.message}</p>{/if}
    {#each spec.fields as f, i (f.key)}
      <label>
        <span>{f.label}</span>
        {#if f.options}
          {#if i === 0}
            <select bind:value={values[f.key]} use:autofocus>
              {#each f.options as o (o)}<option value={o}>{o}</option>{/each}
            </select>
          {:else}
            <select bind:value={values[f.key]}>
              {#each f.options as o (o)}<option value={o}>{o}</option>{/each}
            </select>
          {/if}
        {:else if i === 0}
          <input bind:value={values[f.key]} use:autofocus />
        {:else}
          <input bind:value={values[f.key]} />
        {/if}
      </label>
    {/each}
    {#if error}<p class="error">{error}</p>{/if}
    <div class="buttons">
      <button type="button" onclick={onclose}>Cancel</button>
      {#if spec.fields.length === 0}
        <button type="submit" class={spec.danger ? 'primary danger-fill' : 'primary'} disabled={busy} use:autofocus>{spec.confirm}</button>
      {:else}
        <button type="submit" class={spec.danger ? 'primary danger-fill' : 'primary'} disabled={busy}>{spec.confirm}</button>
      {/if}
    </div>
  </form>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgb(0 0 0 / 0.35);
    display: grid;
    place-items: center;
    z-index: 20;
  }
  .dialog {
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: 4px;
    padding: 14px 16px;
    min-width: 340px;
    max-width: 520px;
    box-shadow: 0 8px 30px rgb(0 0 0 / 0.25);
  }
  h2 {
    font-size: 13px;
    margin: 0 0 10px;
  }
  p {
    margin: 0 0 10px;
  }
  label {
    display: grid;
    grid-template-columns: 110px 1fr;
    align-items: center;
    gap: 8px;
    margin-bottom: 8px;
  }
  .error {
    color: var(--error);
  }
  .buttons {
    display: flex;
    justify-content: flex-end;
    gap: 6px;
    margin-top: 12px;
  }
  .danger-fill {
    background: var(--error);
    border-color: var(--error);
  }
</style>
