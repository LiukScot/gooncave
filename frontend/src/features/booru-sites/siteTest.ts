import type { SiteTestLine } from './ConfiguredSiteCard';

type TestAnswer = {
  ok: boolean;
  status?: number | null;
  error?: string | null;
  cookie?: { ok: boolean; error?: string | null } | null;
};

/** The lines a site test shows: the credentials, then the session cookie when the core tested one. */
export function siteTestLines(res: TestAnswer): SiteTestLine[] {
  const lines = [
    {
      ok: res.ok,
      label: res.ok
        ? `Credentials: OK (HTTP ${res.status ?? '200'})`
        : `Credentials: ${res.error ?? `HTTP ${res.status ?? '?'}`}`
    }
  ];
  if (res.cookie) {
    lines.push({
      ok: res.cookie.ok,
      label: res.cookie.ok ? 'Session cookie: OK' : `Session cookie: ${res.cookie.error ?? 'failed'}`
    });
  }
  return lines;
}

/** The ids of `items` in order, with `id` moved one place up (-1) or down (1); null at either end. */
export function moved<T extends { id: string; sortOrder: number }>(items: readonly T[], id: string, direction: -1 | 1) {
  const sorted = [...items].sort((a, b) => a.sortOrder - b.sortOrder);
  const from = sorted.findIndex((item) => item.id === id);
  const to = from + direction;
  if (from < 0 || to < 0 || to >= sorted.length) return null;
  [sorted[from], sorted[to]] = [sorted[to], sorted[from]];
  return sorted.map((item) => item.id);
}
