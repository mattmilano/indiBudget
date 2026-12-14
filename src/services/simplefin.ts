/**
 * SimpleFIN bank sync, as the window sees it.
 *
 * SimpleFIN is a privacy-focused bank aggregation service: people connect
 * their banks in SimpleFIN's own dashboard and give indiBudget a one-time
 * setup token. indiBudget never sees bank passwords.
 *
 * The token is exchanged for an access URL with a username and password in
 * it. That URL is a credential, so it never reaches JavaScript: Rust claims
 * the token, keeps the URL in the operating system's keychain, makes every
 * request to SimpleFIN, and imports in one database transaction. The commands
 * are in `api.ts`; this module holds the rule for when an automatic sync is
 * due, and how Settings describes where the credential is kept.
 */

import type { SimpleFINStatus } from '../types';

const HOUR_MS = 60 * 60 * 1000;

/** How long after a successful sync the next automatic one is due. */
export const SYNC_PERIOD_MS: Record<SimpleFINStatus['syncInterval'], number | null> = {
  manual: null,
  daily: 24 * HOUR_MS,
  weekly: 7 * 24 * HOUR_MS,
};

/**
 * Whether an automatic sync is due. Only a successful sync moves `lastSync`,
 * so one that failed is still due — the scheduler's own back-off is what stops
 * it being retried every minute. Rust checks the same rule again before it
 * syncs, so two callers racing cannot both import.
 */
export function isSyncDue(status: SimpleFINStatus, now: Date = new Date()): boolean {
  if (!status.connected || !status.autoSync) return false;
  const period = SYNC_PERIOD_MS[status.syncInterval];
  if (period === null) return false;
  if (!status.lastSync) return true;
  const last = Date.parse(status.lastSync);
  if (Number.isNaN(last)) return true;
  return now.getTime() - last >= period;
}

/** Where the credential is kept, in a sentence for Settings. */
export function describeStorage(status: SimpleFINStatus): string | null {
  switch (status.credentialStorage) {
    case 'keychain':
      return "Your SimpleFIN access is kept in this computer's keychain.";
    case 'database':
      return "This computer has no keychain indiBudget can use, so your SimpleFIN access is kept in this budget's database file. Anyone with a copy of that file could read your bank transactions; connect from a computer with a keychain if you can.";
    default:
      return null;
  }
}
