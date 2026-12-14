/**
 * Keeping a screen up to date with what others change.
 *
 * The multi-user store turns the host's news into three signals: `changeTick`
 * (something changed), `needsFullRefresh` (the host started over, or we fell
 * too far behind to be told what changed) and `sessionEpoch` (whose budget, or
 * how much of it, this person may now see). A screen showing budget data
 * answers all three by reading again through its usual paths, so every grant
 * is checked on the way:
 *
 * ```ts
 * useLiveRefresh(load, { busy: () => showEditModal.value });
 * ```
 *
 * While `busy` says a form or dialog is open, change notices wait: re-reading
 * then could reset what the person is typing, or move the record under them.
 * The re-read happens once the dialog closes. A new session does not wait —
 * the stores have already emptied themselves, and leaving a dialog's lists
 * empty would be worse than refilling them behind it.
 *
 * Screens that keep budget data of their own, outside the stores, pass
 * `clear` to forget it when the session changes, and check their replies with
 * the returned `session()` so a slow answer from before cannot put it back:
 *
 * ```ts
 * const live = useLiveRefresh(fetchGoals, { clear: () => (goals.value = []) });
 * async function fetchGoals() {
 *   const current = live.session();
 *   const rows = await api.getGoals();
 *   if (current()) goals.value = rows;
 * }
 * ```
 *
 * Several signals arriving together (a change of access bumps both the epoch
 * and the change tick) cause one re-read, not several.
 *
 * A full-refresh request is acknowledged once the re-read is under way. One
 * that was raised before the screen opened is acknowledged straight away: a
 * screen reads everything when it opens, which is exactly what was asked for.
 */
import { onScopeDispose, watch } from 'vue';
import { useMultiUserStore } from '../stores/multiuser';

export interface LiveRefreshOptions {
  /** True while a form or dialog is open; change notices wait until it is not. */
  busy?: () => boolean;
  /**
   * Forget whatever the screen keeps itself, outside the stores, when the
   * session changes. Runs at once, before the re-read is sent.
   */
  clear?: () => void;
}

export function useLiveRefresh(
  refetch: () => unknown,
  options: LiveRefreshOptions = {}
) {
  const multiuser = useMultiUserStore();

  if (multiuser.needsFullRefresh) multiuser.acknowledgeRefresh();

  let disposed = false;
  let queued = false;
  /** A new session: re-read even with a dialog open. */
  let urgent = false;
  /** A change arrived while a dialog was open. */
  let deferred = false;

  function schedule(isUrgent = false) {
    urgent ||= isUrgent;
    if (queued) return;
    queued = true;
    // Watchers for signals raised in the same tick all run before this does,
    // so they share one re-read.
    queueMicrotask(flush);
  }

  function flush() {
    queued = false;
    if (disposed) return;
    if (!urgent && options.busy?.()) {
      deferred = true;
      return;
    }
    urgent = false;
    deferred = false;
    const wasFullRefresh = multiuser.needsFullRefresh;
    try {
      // Screens report their own read failures; a rejected promise here
      // must not surface as an unhandled one.
      Promise.resolve(refetch()).catch(() => {});
    } catch {
      // As above, for a refetch that throws before returning.
    }
    if (wasFullRefresh) multiuser.acknowledgeRefresh();
  }

  // Synchronous, like the stores: what the screen holds goes before it can
  // be drawn again.
  if (options.clear) {
    watch(() => multiuser.sessionEpoch, options.clear, { flush: 'sync' });
  }
  // The re-read itself is asked for alongside the other signals, so a change
  // that moves the epoch and the change tick together is read once.
  watch(() => multiuser.sessionEpoch, () => schedule(true));
  watch(() => multiuser.changeTick, () => schedule());
  watch(
    () => multiuser.needsFullRefresh,
    (needed) => {
      if (needed) schedule();
    }
  );
  if (options.busy) {
    watch(options.busy, (busy) => {
      if (!busy && deferred) schedule();
    });
  }

  onScopeDispose(() => {
    disposed = true;
  });

  return {
    /**
     * Note the session a request is sent under. The function returned says
     * whether its reply may still be shown.
     */
    session(): () => boolean {
      const epoch = multiuser.sessionEpoch;
      return () => epoch === multiuser.sessionEpoch;
    },
  };
}
