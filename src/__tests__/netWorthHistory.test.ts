/**
 * Net-worth history: compared fairly, and kept to the budget it belongs to.
 */
import { describe, expect, it } from 'vitest';
import { addDays, format } from 'date-fns';
import {
  LEGACY_HISTORY_KEY,
  MAX_SNAPSHOTS,
  historyKey,
  loadHistory,
  netWorthChanges,
  saveHistory,
  scopeFor,
  snapshotOnOrBefore,
  withSnapshot,
  type NetWorthSnapshot,
} from '../utils/netWorthHistory';

function snap(date: string, netWorth: number): NetWorthSnapshot {
  return { date, assets: netWorth, liabilities: 0, netWorth };
}

/** `days` daily snapshots ending on 2026-12-14, net worth rising £10 a day from £1,000. */
function daily(days: number): NetWorthSnapshot[] {
  const first = new Date(2026, 11, 14 - (days - 1));
  return Array.from({ length: days }, (_, i) =>
    snap(format(addDays(first, i), 'yyyy-MM-dd'), 1000 + i * 10)
  );
}

class MemoryStorage implements Storage {
  private items = new Map<string, string>();
  get length() {
    return this.items.size;
  }
  clear() {
    this.items.clear();
  }
  getItem(key: string) {
    return this.items.get(key) ?? null;
  }
  key(index: number) {
    return [...this.items.keys()][index] ?? null;
  }
  removeItem(key: string) {
    this.items.delete(key);
  }
  setItem(key: string, value: string) {
    this.items.set(key, String(value));
  }
}

describe('net-worth comparisons', () => {
  it('with 90 days of data, the 7-day and 30-day changes are distinct and correct', () => {
    const history = daily(90);
    const change = netWorthChanges(history)!;
    // Latest is 1000 + 89×10 = 1890; seven days earlier 1820; thirty, 1590.
    expect(change.weekChange).toBe(70);
    expect(change.monthChange).toBe(300);
    expect(change.weekPercent).toBeCloseTo((70 / 1820) * 100, 10);
    expect(change.monthPercent).toBeCloseTo((300 / 1590) * 100, 10);
  });

  it('uses the most recent snapshot on or before each cutoff when days are missing', () => {
    const history = [
      snap('2026-10-01', 500),
      snap('2026-11-10', 800), // the last one on or before 30 days back (2026-11-14)
      snap('2026-11-20', 900),
      snap('2026-12-05', 1000), // the last one on or before 7 days back (2026-12-07)
      snap('2026-12-14', 1200),
    ];
    const change = netWorthChanges(history)!;
    expect(change.weekChange).toBe(200);
    expect(change.monthChange).toBe(400);
  });

  it('says nothing for a period the history does not reach back to', () => {
    const change = netWorthChanges(daily(10))!;
    expect(change.weekChange).toBe(70);
    expect(change.monthChange).toBeNull();
    expect(change.monthPercent).toBeNull();
  });

  it('needs two snapshots to compare', () => {
    expect(netWorthChanges([])).toBeNull();
    expect(netWorthChanges(daily(1))).toBeNull();
  });

  it('gives no percentage against a net worth of zero', () => {
    const change = netWorthChanges([snap('2026-12-01', 0), snap('2026-12-14', 50)])!;
    expect(change.weekChange).toBe(50);
    expect(change.weekPercent).toBeNull();
  });

  it('subtracts in decimal, not floating point', () => {
    const change = netWorthChanges([snap('2026-12-01', 0.3), snap('2026-12-14', 0.1)])!;
    expect(change.weekChange).toBe(-0.2);
  });

  it('finds the snapshot on the cutoff itself', () => {
    expect(snapshotOnOrBefore(daily(5), '2026-12-12')?.date).toBe('2026-12-12');
    expect(snapshotOnOrBefore(daily(5), '2026-12-01')).toBeNull();
  });
});

describe('recording snapshots', () => {
  it('replaces the day’s snapshot rather than adding a second', () => {
    const next = withSnapshot(daily(3), snap('2026-12-14', 5));
    expect(next).toHaveLength(3);
    expect(next[2].netWorth).toBe(5);
  });

  it('keeps a year at most, newest last', () => {
    const next = withSnapshot(daily(MAX_SNAPSHOTS), snap('2026-12-15', 1));
    expect(next).toHaveLength(MAX_SNAPSHOTS);
    expect(next[next.length - 1].date).toBe('2026-12-15');
  });
});

describe('whose history', () => {
  it('is this computer’s own when not connected', () => {
    expect(scopeFor({ connected: false, lost: false })).toBe('local');
  });

  it('is the host’s, by its fingerprint, when connected', () => {
    expect(
      scopeFor({ connected: true, lost: false, connected_fingerprint: 'AB12cd' })
    ).toBe('host:ab12cd');
  });

  it('is nobody’s when that is not known for certain', () => {
    expect(scopeFor({ connected: true, lost: false, connected_fingerprint: null })).toBeNull();
    expect(scopeFor({ connected: false, lost: true })).toBeNull();
  });

  it('keeps one budget’s snapshots apart from another’s', () => {
    const storage = new MemoryStorage();
    saveHistory(storage, 'local', [snap('2026-12-14', 100)]);
    saveHistory(storage, 'host:aaaa', [snap('2026-12-14', 9000)]);
    expect(loadHistory(storage, 'local')).toEqual([snap('2026-12-14', 100)]);
    expect(loadHistory(storage, 'host:aaaa')).toEqual([snap('2026-12-14', 9000)]);
    expect(loadHistory(storage, 'host:bbbb')).toEqual([]);
  });

  it('moves the history kept before budgets were told apart to the local budget, once', () => {
    const storage = new MemoryStorage();
    const old = [snap('2026-11-01', 10), snap('2026-11-02', 20)];
    storage.setItem(LEGACY_HISTORY_KEY, JSON.stringify(old));

    expect(loadHistory(storage, 'host:aaaa')).toEqual([]);
    expect(storage.getItem(LEGACY_HISTORY_KEY)).toBeNull();
    expect(loadHistory(storage, 'local')).toEqual(old);

    // A later copy under the old key (an older version run again) does not
    // replace what the local budget has recorded since.
    saveHistory(storage, 'local', [...old, snap('2026-12-14', 30)]);
    storage.setItem(LEGACY_HISTORY_KEY, JSON.stringify(old));
    expect(loadHistory(storage, 'local')).toHaveLength(3);
    expect(storage.getItem(LEGACY_HISTORY_KEY)).toBeNull();
  });

  it('skips entries it cannot read', () => {
    const storage = new MemoryStorage();
    storage.setItem(
      historyKey('local'),
      JSON.stringify([snap('2026-12-14', 1), { date: 'yesterday', netWorth: 'lots' }, null])
    );
    expect(loadHistory(storage, 'local')).toEqual([snap('2026-12-14', 1)]);
  });
});
