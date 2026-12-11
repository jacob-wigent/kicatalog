<script lang="ts">
  import { onMount } from 'svelte';
  import { api, type KicadConnection, type LintReport, type ProjectInfo, type SetupReport } from './api';

  let {
    onclose,
    onopenpart,
    toast,
  }: {
    onclose: () => void;
    onopenpart: (id: string) => void;
    toast: (text: string, tone?: 'ok' | 'warn' | 'error') => void;
  } = $props();

  let tab = $state<'connection' | 'setup' | 'projects'>('connection');
  let connection = $state<KicadConnection | null>(null);

  async function loadConnection() {
    try {
      connection = await api.kicadConnection();
    } catch {
      connection = null;
    }
  }

  // Seconds-ago text for a unix time, relative to the server's clock.
  function ago(t: number | null): string {
    if (t === null || !connection) return 'never';
    const s = Math.max(0, connection.now - t);
    if (s < 60) return `${s} s ago`;
    if (s < 3600) return `${Math.floor(s / 60)} min ago`;
    return new Date(t * 1000).toLocaleString();
  }
  const clock = (t: number) => new Date(t * 1000).toLocaleTimeString();
  let setup = $state<SetupReport | null>(null);
  let setupError = $state('');
  let applied = $state<string[]>([]);
  let busy = $state(false);

  let projects = $state<ProjectInfo[]>([]);
  let newProject = $state('');
  let current = $state<string | null>(null);
  let report = $state<LintReport | null>(null);

  async function check() {
    setupError = '';
    try {
      setup = await api.kicadSetup();
    } catch (e) {
      setupError = (e as Error).message;
    }
  }

  async function apply() {
    busy = true;
    try {
      const r = await api.applyKicadSetup();
      applied = r.changes;
      setup = r.report;
      toast(r.changes.length ? `KiCad configured (${r.changes.length} change(s)); start KiCad to use it` : 'KiCad was already configured');
    } catch (e) {
      toast((e as Error).message, 'error');
    } finally {
      busy = false;
    }
  }

  async function loadProjects() {
    projects = await api.projects();
  }

  async function addProject() {
    try {
      projects = await api.addProject(newProject.trim());
      const added = newProject.trim();
      newProject = '';
      await runLint(added);
    } catch (e) {
      toast((e as Error).message, 'error');
    }
  }

  async function removeProject(path: string) {
    projects = await api.removeProject(path);
    if (current === path) {
      current = null;
      report = null;
    }
  }

  async function runLint(path: string) {
    current = path;
    report = null;
    try {
      report = await api.lint(path);
    } catch (e) {
      toast((e as Error).message, 'error');
    }
  }

  async function relink() {
    if (!current) return;
    busy = true;
    try {
      const r = await api.relink(current);
      toast(`Relinked ${r.changes.length} symbol(s); backups were saved first`);
      await runLint(current);
    } catch (e) {
      toast((e as Error).message, 'error');
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    check();
    loadProjects();
    loadConnection();
    const timer = setInterval(loadConnection, 5000);
    return () => clearInterval(timer);
  });

  const statusLabel = { ok: 'OK', missing: 'Missing', differs: 'Needs change' } as const;
  const kindLabel: Record<string, string> = {
    managed: 'Part',
    stale: 'Out of date',
    renamed: 'Renamed',
    unknown_part: 'Unknown part',
    atomic: 'Atomic placed',
    unmanaged: 'Not a part',
  };
  let renamedCount = $derived(report?.findings.filter((f) => f.kind === 'renamed').length ?? 0);
  let shownFindings = $derived(report?.findings.filter((f) => f.kind !== 'managed') ?? []);
</script>

<div class="backdrop" role="presentation" onkeydown={(e) => e.key === 'Escape' && onclose()}>
  <div class="dialog">
    <header>
      <h2>KiCad</h2>
      <div class="tabs">
        <button class:active={tab === 'connection'} onclick={() => (tab = 'connection')}>Connection</button>
        <button class:active={tab === 'setup'} onclick={() => (tab = 'setup')}>KiCad setup</button>
        <button class:active={tab === 'projects'} onclick={() => (tab = 'projects')}>Projects &amp; schematic check</button>
      </div>
      <span class="spacer"></span>
      <button onclick={onclose}>Close</button>
    </header>

    {#if tab === 'connection'}
      <div class="body">
        {#if connection}
          <p class="state {connection.state}">{connection.message}</p>
          <table>
            <tbody>
              <tr><td>KiCad</td><td>{connection.kicad_version ? `KiCad ${connection.kicad_version}` : connection.kicad_running.length ? 'running' : 'not running'}</td></tr>
              <tr><td>Last request from KiCad</td><td>{ago(connection.last_request_at)}</td></tr>
              <tr><td>Part categories loaded</td><td>{ago(connection.categories_loaded_at)}</td></tr>
            </tbody>
          </table>
          <details>
            <summary>Request log ({connection.requests.length})</summary>
            <p class="muted">
              KiCatalog server started {clock(connection.server_started)}. KiCad reads the category list only when it loads the library,
              then polls each category's part list.
            </p>
            <table class="log">
              <thead><tr><th>Time</th><th>Request</th><th>Entries</th><th>Client</th><th></th></tr></thead>
              <tbody>
                {#each connection.requests as r, i (i)}
                  <tr>
                    <td class="mono">{clock(r.at)}</td>
                    <td class="mono">/{r.path}</td>
                    <td>{r.items ?? ''}</td>
                    <td class="muted">{r.user_agent || '?'}</td>
                    <td>
                      {#if !r.token_ok}<span class="chip differs">wrong token</span>{/if}
                      {#if r.fallback}<span class="chip differs">served last good data</span>{/if}
                    </td>
                  </tr>
                {:else}
                  <tr><td colspan="5" class="muted">No requests from KiCad since KiCatalog started.</td></tr>
                {/each}
              </tbody>
            </table>
          </details>
        {:else}
          <p class="muted">Loading…</p>
        {/if}
      </div>
    {:else if tab === 'setup'}
      <div class="body">
        <p class="muted">
          KiCatalog registers itself in KiCad's <b>global</b> library tables: your atomic libraries as one hidden entry (editable
          in the Symbol and Footprint Editors, never offered in the symbol chooser), and the parts as an HTTP library. It also sets
          the <span class="mono">KICATALOG</span> path variable. KiCad must be closed while this is applied; every KiCad file is
          backed up first.
        </p>
        {#if setupError}<p class="error">{setupError}</p>{/if}
        {#if setup}
          <p class="muted">KiCad configuration folder: <span class="mono">{setup.config_dir ?? 'not found'}</span></p>
          {#if setup.kicad_running.length}
            <p class="error">KiCad is running ({setup.kicad_running.join(', ')}). Close it before applying.</p>
          {/if}
          <table>
            <tbody>
              {#each setup.items as i (i.key)}
                <tr>
                  <td><span class="chip {i.status}">{statusLabel[i.status]}</span></td>
                  <td>{i.label}</td>
                  <td class="mono muted wrap">{i.detail}</td>
                </tr>
              {/each}
            </tbody>
          </table>
          {#if setup.removals.length}
            <h4>Will be removed (earlier or duplicate entries)</h4>
            <ul>{#each setup.removals as r (r)}<li class="mono">{r}</li>{/each}</ul>
          {/if}
          {#if setup.notes.length}
            <h4>Notes</h4>
            <ul>{#each setup.notes as n (n)}<li>{n}</li>{/each}</ul>
          {/if}
          {#if applied.length}
            <h4>Changed</h4>
            <ul>{#each applied as c (c)}<li class="mono">{c}</li>{/each}</ul>
          {/if}
          <div class="buttons">
            <button onclick={check}>Check again</button>
            <a class="button" href={api.httplibUrl} download>Download .kicad_httplib</a>
            <button class="primary" disabled={busy || setup.all_ok || setup.kicad_running.length > 0} onclick={apply}>
              {setup.all_ok ? 'KiCad is set up' : 'Apply to KiCad'}
            </button>
          </div>
        {/if}
      </div>
    {:else}
      <div class="body projects">
        <div class="add">
          <input placeholder="Path to a KiCad project folder or .kicad_pro file" bind:value={newProject} />
          <button onclick={addProject} disabled={!newProject.trim()}>Add project</button>
        </div>
        <div class="split">
          <ul class="plist">
            {#each projects as p (p.path)}
              <li class:sel={current === p.path}>
                <button class="name" onclick={() => runLint(p.path)} title={p.path}>
                  {p.name}{#if !p.exists}<span class="error"> (missing)</span>{/if}
                </button>
                <button class="x" title="Forget this project" onclick={() => removeProject(p.path)}>×</button>
              </li>
            {:else}
              <li class="muted">No projects yet. Add one to check its schematics.</li>
            {/each}
          </ul>
          <div class="results">
            {#if report}
              <div class="summary">
                <span>{report.files.length} schematic file(s)</span>
                {#each Object.entries(report.counts) as [k, n] (k)}<span class="chip k-{k}">{kindLabel[k] ?? k}: {n}</span>{/each}
                <span class="spacer"></span>
                {#if renamedCount}
                  <button class="primary" disabled={busy || report.open_in_kicad} onclick={relink}
                    title={report.open_in_kicad ? 'Close the project in KiCad first' : ''}>Relink {renamedCount} renamed part(s)</button>
                {/if}
                <button onclick={() => current && runLint(current)}>Check again</button>
              </div>
              {#if report.open_in_kicad}<p class="warn">The project is open in KiCad: relinking is disabled until you close it.</p>{/if}
              <table class="findings">
                <thead><tr><th>Ref</th><th>Kind</th><th>Library id</th><th>Details</th><th>File</th></tr></thead>
                <tbody>
                  {#each shownFindings as f, i (i)}
                    <tr class={f.severity}>
                      <td class="mono">{f.reference}</td>
                      <td>{kindLabel[f.kind]}</td>
                      <td class="mono">{f.lib_id}</td>
                      <td>
                        {f.message}
                        {#if f.part_id && f.kind !== 'unknown_part'}<button class="link" onclick={() => onopenpart(f.part_id!)}>open part</button>{/if}
                      </td>
                      <td class="mono muted">{f.file}</td>
                    </tr>
                  {:else}
                    <tr><td colspan="5" class="good">Every placed symbol is an up-to-date KiCatalog part.</td></tr>
                  {/each}
                </tbody>
              </table>
            {:else if current}
              <p class="muted">Checking…</p>
            {:else}
              <p class="muted">Select a project to check its schematics: atomic symbols placed directly, parts renamed since placement,
                out-of-date fields, and symbols from other libraries.</p>
            {/if}
          </div>
        </div>
      </div>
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
    z-index: 12;
  }
  .dialog {
    width: min(1150px, 95vw);
    height: min(760px, 92vh);
    display: grid;
    grid-template-rows: auto 1fr;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: 4px;
    box-shadow: 0 8px 30px rgb(0 0 0 / 0.25);
  }
  header {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 12px;
    border-bottom: 1px solid var(--border);
  }
  h2 {
    font-size: 13px;
    margin: 0;
  }
  .state {
    font-weight: 600;
    padding: 6px 10px;
    border-radius: 4px;
    background: var(--hover);
  }
  .state.connected {
    color: var(--good, #2a7);
  }
  .state.restart_needed,
  .state.bad_token,
  .state.not_loaded {
    color: var(--warn, #b80);
  }
  .log td {
    white-space: nowrap;
  }
  details {
    margin-top: 12px;
  }
  summary {
    cursor: pointer;
  }
  h4 {
    margin: 12px 0 4px;
    font-size: 11px;
    text-transform: uppercase;
    color: var(--muted);
  }
  .tabs button.active {
    background: var(--select);
  }
  .spacer {
    flex: 1;
  }
  .body {
    padding: 10px 14px;
    overflow: auto;
    min-height: 0;
  }
  table {
    border-collapse: collapse;
    width: 100%;
  }
  td,
  th {
    padding: 3px 8px 3px 0;
    text-align: left;
    vertical-align: top;
  }
  .wrap {
    word-break: break-all;
  }
  .chip {
    font-size: 11px;
    border-radius: 3px;
    padding: 0 6px;
    border: 1px solid var(--border);
    white-space: nowrap;
  }
  .chip.ok {
    color: var(--ok);
    border-color: var(--ok);
  }
  .chip.missing,
  .chip.differs {
    color: var(--warning);
    border-color: var(--warning);
  }
  .buttons {
    display: flex;
    gap: 6px;
    justify-content: flex-end;
    margin-top: 12px;
  }
  .button {
    font: inherit;
    color: var(--text);
    background: var(--panel-alt);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 2px 8px;
    text-decoration: none;
  }
  .error {
    color: var(--error);
  }
  .warn {
    color: var(--warning);
  }
  .good {
    color: var(--ok);
  }
  .projects {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .add {
    display: flex;
    gap: 6px;
  }
  .add input {
    flex: 1;
  }
  .split {
    display: grid;
    grid-template-columns: 220px 1fr;
    gap: 10px;
    min-height: 0;
    flex: 1;
  }
  .plist {
    list-style: none;
    margin: 0;
    padding: 0;
    border-right: 1px solid var(--border);
  }
  .plist li {
    display: flex;
  }
  .plist li.sel {
    background: var(--select);
  }
  .plist .name {
    flex: 1;
    text-align: left;
    border: none;
    background: none;
  }
  .plist .x {
    border: none;
    background: none;
  }
  .results {
    min-width: 0;
    overflow: auto;
  }
  .summary {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
    margin-bottom: 6px;
  }
  .findings th {
    color: var(--muted);
    font-weight: normal;
    border-bottom: 1px solid var(--border);
  }
  .findings tr.error td:first-child {
    box-shadow: inset 3px 0 var(--error);
    padding-left: 6px;
  }
  .findings tr.warning td:first-child {
    box-shadow: inset 3px 0 var(--warning);
    padding-left: 6px;
  }
  .findings tr.info td:first-child {
    box-shadow: inset 3px 0 var(--info);
    padding-left: 6px;
  }
  .link {
    border: none;
    background: none;
    color: var(--accent);
    padding: 0 4px;
  }
</style>
