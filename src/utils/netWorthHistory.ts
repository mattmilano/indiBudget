/**
 * Net-worth history: one snapshot a day, kept on this computer.
 *
 * The history belongs to a budget, not to the computer. A laptop that has
 * joined another household's budget must keep that household's snapshots
 * apart from its own, and must never show one budget's history while another
 * is on screen. So each budget has its own key: this computer's own budget,
 * or a host, named by its identity fingerprint — the one thing about a host
 * that stays the same when its address or name changes.
 */
import { format, subDays } from 'date-fns';
import { parseMoney, percentage, subtractMoney, toNumber } from './money';
import { localDate } from './dates';

export interface NetWorthSnapshot {
  /** A plain calendar date, "2026-12-14". */
  date: string;
  assets: number;
  liabilities: number;
  netWorth: number;
}

export interface NetWorthChange {
  weekChange: number | null;
  weekPercent: number | null;
  monthChange: number | null;
  monthPercent: number | null;
}

/** Where history was kept before it was kept per budget. */
export const LEGACY_HISTORY_KEY = 'indibudget_networth_history';
const HISTORY_KEY_PREFIX = 'indibudget_networth_history:';

/** At most a year of daily snapshots. */
export const MAX_SNAPSHOTS = 365;

/** Which budget's history: this computer's own, or a host's. */
export type HistoryScope = 'local' | `host:${string}`;

/** The parts of the sharing status that decide whose budget is on screen. */
export interface ScopeStatus {
  connected: boolean;
  lost: boolean;
  connected_fingerprint?: string | null;
}

/**
 * The budget on screen, or `null` when that is not known for certain — the
 * connection was lost, or a host did not say who it is. With no scope nothing
 * is shown and nothing is recorded: a snapshot filed under the wrong budget
 * would mix two households' figures for good.
 */
export function scopeFor(status: ScopeStatus): HistoryScope | null {
  if (status.lost) return null;
  if (status.connected) {
    const fingerprint = status.connected_fingerprint?.trim().toLowerCase();
    return fingerprint ? `host:${fingerprint}` : null;
  }
  return 'local';
}

export function historyKey(scope: HistoryScope): string {
  return `${HISTORY_KEY_PREFIX}${scope}`;
}

function isSnapshot(value: unknown): value is NetWorthSnapshot {
  if (!value || typeof value !== 'object') return false;
  const s = value as Record<string, unknown>;
  return (
    typeof s.date === 'string' &&
    /^\d{4}-\d{2}-\d{2}$/.test(s.date) &&
    typeof s.assets === 'number' &&
    typeof s.liabilities === 'number' &&
    typeof s.netWorth === 'number'
  );
}

/**
 * History kept before it was kept per budget belongs to this computer's own
 * budget: there is no telling which entries, if any, were read from a host.
 * Moved once, and only if the local history has not been started already.
 */
export function migrateLegacyHistory(storage: Storage) {
  const legacy = storage.getItem(LEGACY_HISTORY_KEY);
  if (legacy === null) return;
  const localKey = historyKey('local');
  if (storage.getItem(localKey) === null) {
    storage.setItem(localKey, legacy);
  }
  storage.removeItem(LEGACY_HISTORY_KEY);
}

/** The history for one budget, oldest first. Unreadable entries are skipped. */
export function loadHistory(storage: Storage, scope: HistoryScope): NetWorthSnapshot[] {
  migrateLegacyHistory(storage);
  const stored = storage.getItem(historyKey(scope));
  if (!stored) return [];
  const parsed: unknown = JSON.parse(stored);
  if (!Array.isArray(parsed)) return [];
  return parsed.filter(isSnapshot).sort((a, b) => a.date.localeCompare(b.date));
}

export function saveHistory(storage: Storage, scope: HistoryScope, history: NetWorthSnapshot[]) {
  storage.setItem(historyKey(scope), JSON.stringify(history));
}

/**
 * The history with `snapshot` in it: replacing any snapshot already taken
 * that day, in date order, and no longer than a year.
 */
export function withSnapshot(
  history: NetWorthSnapshot[],
  snapshot: NetWorthSnapshot
): NetWorthSnapshot[] {
  const next = history.filter((h) => h.date !== snapshot.date);
  next.push(snapshot);
  next.sort((a, b) => a.date.localeCompare(b.date));
  return next.length > MAX_SNAPSHOTS ? next.slice(-MAX_SNAPSHOTS) : next;
}

/**
 * The most recent snapshot taken on or before `cutoff`, from a history in
 * date order. The snapshots are not daily without fail — the app is not
 * opened every day — so the comparison point is the nearest earlier one.
 */
export function snapshotOnOrBefore(
  history: NetWorthSnapshot[],
  cutoff: string
): NetWorthSnapshot | null {
  for (let i = history.length - 1; i >= 0; i -= 1) {
    if (history[i].date <= cutoff) return history[i];
  }
  return null;
}

function changeSince(latest: NetWorthSnapshot, earlier: NetWorthSnapshot | null) {
  if (!earlier) return { change: null, percent: null };
  const change = subtractMoney(latest.netWorth, earlier.netWorth);
  const base = parseMoney(earlier.netWorth).abs();
  return {
    change: toNumber(change),
    percent: base.isZero() ? null : toNumber(percentage(change.toString(), base.toString())),
  };
}

/**
 * How net worth moved over the last 7 and 30 days, measured from the latest
 * snapshot back to the most recent one on or before each cutoff. A change is
 * `null` when the history does not reach back that far.
 */
export function netWorthChanges(history: NetWorthSnapshot[]): NetWorthChange | null {
  if (history.length < 2) return null;
  const latest = history[history.length - 1];
  const day = localDate(latest.date);
  const cutoff = (days: number) => format(subDays(day, days), 'yyyy-MM-dd');

  const week = changeSince(latest, snapshotOnOrBefore(history, cutoff(7)));
  const month = changeSince(latest, snapshotOnOrBefore(history, cutoff(30)));
  return {
    weekChange: week.change,
    weekPercent: week.percent,
    monthChange: month.change,
    monthPercent: month.percent,
  };
}
