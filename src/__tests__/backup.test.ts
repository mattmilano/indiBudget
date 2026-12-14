import { describe, expect, it } from 'vitest';
import { describeRestoreResult, restoreModeExplanation, restoreTotals } from '../utils/backup';
import type { RestoreCounts, RestoreReport } from '../types';

function counts(label: string, c: Partial<RestoreCounts>): RestoreCounts {
  return {
    kind: label.toLowerCase(),
    label,
    singular: label.toLowerCase().replace(/s$/, ''),
    in_backup: 0,
    added: 0,
    already_present: 0,
    kept_existing: 0,
    replaced: 0,
    ...c,
  };
}

function report(kinds: RestoreCounts[]): RestoreReport {
  return {
    mode: 'merge',
    dry_run: false,
    backup: {
      version: '2.0',
      created_at: '2026-12-01T00:00:00Z',
      app_version: '1.1.0',
      account_count: 0,
      transaction_count: 0,
      category_count: 0,
      budget_count: 0,
      recurring_count: 0,
      goal_count: 0,
      goal_contribution_count: 0,
      category_rule_count: 0,
      cancelled_subscription_count: 0,
      excluded: [],
    },
    kinds,
  };
}

describe('describeRestoreResult', () => {
  it('reports what was actually added, not what the file held', () => {
    const r = report([
      counts('Accounts', { in_backup: 3, added: 1, already_present: 2 }),
      counts('Transactions', { in_backup: 10, added: 4, already_present: 5, kept_existing: 1 }),
    ]);
    expect(restoreTotals(r)).toEqual({ added: 5, alreadyPresent: 7, keptExisting: 1 });
    expect(describeRestoreResult(r)).toBe(
      'Restore complete. Added 1 account, 4 transactions. 7 records were already here and skipped. ' +
        '1 record has changed since the backup was made; this budget’s copy was kept.',
    );
  });

  it('says plainly when a repeat restore adds nothing', () => {
    const r = report([counts('Accounts', { in_backup: 2, already_present: 2 })]);
    expect(describeRestoreResult(r)).toContain('Nothing was added');
  });
});

describe('restoreModeExplanation', () => {
  it('tells an exact copy from a merge', () => {
    expect(restoreModeExplanation('empty')).toContain('exact copy');
    expect(restoreModeExplanation('merge')).toContain('only records this budget does not have are added');
  });
});
