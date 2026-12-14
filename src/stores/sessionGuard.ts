/**
 * Keeping a store's financial data to the session it was read in.
 *
 * Whose budget is on screen, and what this person may see of it, can change
 * without the window closing: signing in to a host, leaving it, the
 * connection dropping, or an administrator narrowing someone's access. When it
 * does, `sessionEpoch` moves on, and a store holding records from before must
 * not go on showing them — nor let a slow reply to a request sent before the
 * change put them back.
 *
 * Call this from inside a store's setup with a function that empties it:
 *
 * ```ts
 * const session = guardSession(() => { accounts.value = []; });
 *
 * const epoch = session.epoch();
 * const rows = await api.getAccounts();
 * if (!session.isCurrent(epoch)) return; // asked for under the old session
 * accounts.value = rows;
 * ```
 */
import { watch } from 'vue';
import { useMultiUserStore } from './multiuser';

export interface SessionGuard {
  /** The session a request is being sent under. */
  epoch(): number;
  /** Whether a reply to a request sent under `epoch` may still be shown. */
  isCurrent(epoch: number): boolean;
}

export function guardSession(clear: () => void): SessionGuard {
  const multiuser = useMultiUserStore();

  // Synchronous, so the records are gone before anything else reacts to the
  // change: a screen re-rendering in the same tick must not catch a glimpse
  // of the old budget.
  watch(() => multiuser.sessionEpoch, () => clear(), { flush: 'sync' });

  return {
    epoch: () => multiuser.sessionEpoch,
    isCurrent: (epoch) => epoch === multiuser.sessionEpoch,
  };
}
