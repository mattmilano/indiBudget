// Words for backups and restores, kept apart from the screens so the same
// sentences appear wherever a backup is mentioned and can be tested.
import type { RestoreMode, RestoreReport } from '../types';

/** Shown beside every unprotected export, before and after it is made. */
export const PLAINTEXT_WARNING =
  'Without a password the backup is plain text: anyone who has the file can read every account, transaction, payee and note in it.';

/** Shown when a password is chosen, because nothing can recover it. */
export const PASSWORD_WARNING =
  'If you forget this password the backup cannot be opened. indiBudget cannot recover it for you.';

/** What a restore never touches, matching what a backup never holds. */
export const NEVER_RESTORED =
  'A restore never changes this computer’s settings (including SimpleFIN access), the people who can sign in or what they may see, paired devices, or the app password. Backups do not contain them.';

export const MIN_BACKUP_PASSWORD_LENGTH = 8;

/** A sentence describing what restoring will do, shown before confirming. */
export function restoreModeExplanation(mode: RestoreMode): string {
  return mode === 'empty'
    ? 'This budget has no records of its own yet, so restoring makes an exact copy of the backup, with every record as it was. Built-in categories take the backup’s names and colours.'
    : 'This budget already has data, so the backup will be merged into it: only records this budget does not have are added. Nothing already here is changed or removed; where both hold the same record, this budget’s copy is kept.';
}

function count(n: number, singular: string, label: string): string {
  return `${n} ${n === 1 ? singular : label.toLowerCase()}`;
}

/** Totals across every kind of record. */
export function restoreTotals(report: RestoreReport) {
  return report.kinds.reduce(
    (t, k) => ({
      added: t.added + k.added + k.replaced,
      alreadyPresent: t.alreadyPresent + k.already_present,
      keptExisting: t.keptExisting + k.kept_existing,
    }),
    { added: 0, alreadyPresent: 0, keptExisting: 0 },
  );
}

/**
 * One or two sentences saying what a finished restore actually did, from the
 * counts the backend reports rather than the counts the file claims.
 */
export function describeRestoreResult(report: RestoreReport): string {
  const totals = restoreTotals(report);
  const added = report.kinds
    .filter((k) => k.added + k.replaced > 0)
    .map((k) => count(k.added + k.replaced, k.singular, k.label));

  const parts: string[] = [];
  parts.push(
    added.length > 0
      ? `Restore complete. Added ${added.join(', ')}.`
      : 'Restore complete. Nothing was added: everything in the backup is already in this budget.',
  );
  if (totals.alreadyPresent > 0) {
    parts.push(`${totals.alreadyPresent} ${totals.alreadyPresent === 1 ? 'record was' : 'records were'} already here and skipped.`);
  }
  if (totals.keptExisting > 0) {
    parts.push(
      `${totals.keptExisting} ${totals.keptExisting === 1 ? 'record has' : 'records have'} changed since the backup was made; this budget’s ${totals.keptExisting === 1 ? 'copy was' : 'copies were'} kept.`,
    );
  }
  return parts.join(' ');
}
