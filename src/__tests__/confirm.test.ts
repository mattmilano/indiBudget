/**
 * "Are you sure?" must be able to say no.
 *
 * In the app, `window.confirm` returns a promise (Tauri's dialog plugin
 * replaces it), and a promise is truthy — so `if (!confirm(...)) return;`
 * went ahead whatever the person answered. These tests pin the helper's
 * behaviour, and refuse any new bare `confirm(` call in the source.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { askToConfirm } from '../utils/confirm';

describe('askToConfirm', () => {
  afterEach(() => vi.unstubAllGlobals());

  it("honours a 'No' from Tauri's promise-returning confirm", async () => {
    vi.stubGlobal('window', { confirm: () => Promise.resolve(false) });
    expect(await askToConfirm('Delete?')).toBe(false);
  });

  it("honours a 'Yes' from Tauri's promise-returning confirm", async () => {
    vi.stubGlobal('window', { confirm: () => Promise.resolve(true) });
    expect(await askToConfirm('Delete?')).toBe(true);
  });

  it("still works with a browser's ordinary confirm", async () => {
    vi.stubGlobal('window', { confirm: () => false });
    expect(await askToConfirm('Delete?')).toBe(false);
  });
});

function sourceFiles(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return name === '__tests__' ? [] : sourceFiles(path);
    return /\.(vue|ts)$/.test(name) ? [path] : [];
  });
}

describe('the source', () => {
  it('asks every yes-or-no question through askToConfirm', () => {
    const root = join(__dirname, '..');
    const offenders = sourceFiles(root)
      .filter((path) => !path.endsWith(join('utils', 'confirm.ts')))
      .filter((path) => /(^|[^\w.])(window\.)?confirm\(/m.test(readFileSync(path, 'utf8')));
    expect(offenders).toEqual([]);
  });
});
