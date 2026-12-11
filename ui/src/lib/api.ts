// Client for the KiCatalog localhost API. Types mirror the Rust structs' JSON.

export type Kind = 'symbol' | 'footprint';

export interface LibraryEntry {
  kind: Kind;
  name: string;
  format: 'symdir' | 'single_file' | 'pretty';
  path: string;
  in_table: boolean;
  item_count: number;
}

export interface SymbolEntry {
  lib: string;
  path: string;
  name: string;
  extends: string | null;
  uid: string | null;
  reference: string;
  value: string;
  footprint: string;
  datasheet: string;
  description: string;
  keywords: string;
  fp_filters: string[];
  pin_count: number;
  pin_numbers: string[];
  unit_count: number;
  is_power: boolean;
  properties: [string, string][];
  used_by: number;
}

export interface ModelStatus {
  path: string;
  resolved: string | null;
  exists: boolean;
  in_repo: boolean;
}

export interface FootprintEntry {
  lib: string;
  path: string;
  name: string;
  uid: string | null;
  description: string;
  tags: string;
  pad_count: number;
  pad_numbers: number;
  pad_names: string[];
  attributes: string[];
  models: string[];
  properties: [string, string][];
  model_status: ModelStatus[];
  used_by: number;
}

export interface Problem {
  severity: 'error' | 'warning' | 'info';
  code: string;
  message: string;
  kind: Kind | null;
  lib: string | null;
  name: string | null;
  part: string | null;
  fix: string | null;
}

export interface ParamDef {
  label: string;
  type: 'number' | 'int' | 'text' | 'enum' | 'bool';
  unit?: string;
  values?: string[];
  description?: string;
  unit_symbol?: string | null;
}

export interface PartType {
  label: string;
  params: string[];
  required: string[];
  value: string;
  description: string;
  only_if: Record<string, Record<string, string>>;
}

export interface Registry {
  params: Record<string, ParamDef>;
  common: PartType;
  types: Record<string, PartType>;
  using_defaults: boolean;
  problems: string[];
}

export type ParamValue = number | string | boolean;

export interface PartIssue {
  field: string;
  severity: 'error' | 'warning' | 'info';
  message: string;
}

export interface Generated {
  value: string;
  description: string;
  keywords: string;
  params: Record<string, string>;
  inputs: Record<string, string>;
}

export interface PartEntry {
  id: string;
  type: string;
  mpn: string;
  manufacturer: string;
  datasheet: string;
  symbol: string | null;
  footprint: string | null;
  value: string | null;
  description: string | null;
  keywords: string;
  params: Record<string, ParamValue>;
  path: string;
  symbol_ref: string | null;
  footprint_ref: string | null;
  generated: Generated;
  issues: PartIssue[];
}

/** What the part editor edits and sends; parameter values are typed text. */
export interface PartInput {
  id?: string;
  type: string;
  mpn: string;
  manufacturer: string;
  datasheet: string;
  symbol: string | null;
  footprint: string | null;
  value: string;
  description: string;
  keywords: string;
  params: Record<string, string>;
}

export interface KicadRecord {
  id: string;
  name: string;
  symbolIdStr: string;
  description: string;
  keywords: string;
  fields: Record<string, { value: string; visible: string }>;
}

export interface PartPreview {
  issues: PartIssue[];
  generated: Generated;
  symbol_ref: string | null;
  footprint_ref: string | null;
  record: KicadRecord | null;
}

export interface Index {
  libraries: LibraryEntry[];
  symbols: SymbolEntry[];
  footprints: FootprintEntry[];
  parts: PartEntry[];
  registry: Registry;
  problems: Problem[];
}

export interface GitStatus {
  is_repo: boolean;
  branch: string | null;
  upstream: string | null;
  ahead: number;
  behind: number;
  dirty: number;
  conflicts: number;
  in_progress: string | null;
}

export interface Status {
  library: string;
  preview_available: boolean;
  git: GitStatus;
  kicad: { kicad_cli: string | null; version: string | null };
}

export interface OpResult {
  message: string;
  warnings: string[];
  commit: string | null;
}

export interface StockItem {
  lib: string;
  name: string;
}

export interface SetupItem {
  key: string;
  label: string;
  status: 'ok' | 'missing' | 'differs';
  detail: string;
}

export interface SetupReport {
  config_dir: string | null;
  httplib_path: string;
  items: SetupItem[];
  removals: string[];
  notes: string[];
  kicad_running: string[];
  all_ok: boolean;
}

export interface ProjectInfo {
  path: string;
  name: string;
  exists: boolean;
}

export interface Finding {
  file: string;
  reference: string;
  lib_id: string;
  kind: 'managed' | 'stale' | 'renamed' | 'unknown_part' | 'atomic' | 'unmanaged';
  severity: 'error' | 'warning' | 'info';
  message: string;
  part_id: string | null;
  relink_to: string | null;
}

export interface LintReport {
  project: string;
  files: string[];
  findings: Finding[];
  parts_used: Record<string, string[]>;
  counts: Record<string, number>;
  open_in_kicad: boolean;
}

export type ConnectionState = 'connected' | 'restart_needed' | 'bad_token' | 'not_loaded' | 'idle' | 'kicad_not_running';

export interface KicadRequest {
  at: number;
  path: string;
  user_agent: string;
  token_ok: boolean;
  items: number | null;
  fallback: boolean;
}

export interface KicadConnection {
  state: ConnectionState;
  message: string;
  server_started: number;
  now: number;
  kicad_running: string[];
  kicad_version: string | null;
  last_request_at: number | null;
  categories_loaded_at: number | null;
  restart_needed: boolean;
  requests: KicadRequest[];
}

export type Usage = Record<string, { project: string; path: string; references: string[] }[]>;

async function request<T>(method: string, url: string, body?: unknown): Promise<T> {
  const res = await fetch(url, {
    method,
    headers: body === undefined ? undefined : { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  const data = text ? JSON.parse(text) : null;
  if (!res.ok) throw new Error(data?.error ?? `${res.status} ${res.statusText}`);
  return data as T;
}

const enc = encodeURIComponent;

export const api = {
  status: () => request<Status>('GET', '/api/status'),
  index: () => request<Index>('GET', '/api/index'),
  rescan: () => request<unknown>('POST', '/api/rescan'),
  op: (body: Record<string, unknown>) => request<OpResult>('POST', '/api/ops', body),
  stockSearch: (kind: Kind, q: string) =>
    request<{ total: number; items: StockItem[] }>('GET', `/api/stock/${kind}?q=${enc(q)}&limit=500`),
  stockItem: (kind: Kind, lib: string, name: string) =>
    request<{ lib: string; info: Record<string, unknown> }>('GET', `/api/stock/${kind}/${enc(lib)}/${enc(name)}`),
  partPreview: (input: PartInput) => request<PartPreview>('POST', '/api/parts/preview', input),
  httplibUrl: '/api/kicad/httplib',
  kicadSetup: () => request<SetupReport>('GET', '/api/kicad/setup'),
  kicadConnection: () => request<KicadConnection>('GET', '/api/kicad/connection'),
  applyKicadSetup: () => request<{ changes: string[]; report: SetupReport }>('POST', '/api/kicad/setup'),
  projects: () => request<ProjectInfo[]>('GET', '/api/projects'),
  addProject: (project: string) => request<ProjectInfo[]>('POST', '/api/projects', { project }),
  removeProject: (project: string) => request<ProjectInfo[]>('POST', '/api/projects/remove', { project }),
  lint: (project: string) => request<LintReport>('POST', '/api/lint', { project }),
  relink: (project: string) => request<{ changes: string[] }>('POST', '/api/relink', { project }),
  usage: () => request<Usage>('GET', '/api/usage'),
  previewUrl: (source: 'repo' | 'stock', kind: Kind, lib: string, name: string, unit = 1, bust = 0) =>
    `/api/preview/${source}/${kind}/${enc(lib)}/${enc(name)}?unit=${unit}&v=${bust}`,
};
