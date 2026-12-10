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
  unit_count: number;
  is_power: boolean;
  properties: [string, string][];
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
  attributes: string[];
  models: string[];
  properties: [string, string][];
  model_status: ModelStatus[];
}

export interface Problem {
  severity: 'error' | 'warning' | 'info';
  code: string;
  message: string;
  kind: Kind | null;
  lib: string | null;
  name: string | null;
  fix: string | null;
}

export interface Index {
  libraries: LibraryEntry[];
  symbols: SymbolEntry[];
  footprints: FootprintEntry[];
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
  previewUrl: (source: 'repo' | 'stock', kind: Kind, lib: string, name: string, unit = 1, bust = 0) =>
    `/api/preview/${source}/${kind}/${enc(lib)}/${enc(name)}?unit=${unit}&v=${bust}`,
};
