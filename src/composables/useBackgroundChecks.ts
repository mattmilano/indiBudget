/**
 * The checks that run on their own while the app is open: SimpleFIN
 * auto-sync and bill reminders.
 *
 * Both preferences used to be saved and then never acted on. Now, once the
 * app is ready, a check runs straight away and then every hour; each part
 * decides for itself whether there is anything to do:
 *
 * - **Auto-sync** runs when the saved interval (daily or weekly) has passed
 *   since the last *successful* sync. Rust records that time only when a sync
 *   lands, and checks it again itself, so a check repeated, or racing a press
 *   of Sync Now, never imports twice. A failed or offline sync leaves the time
 *   alone, is logged once rather than every hour, and backs off before trying
 *   again; coming back online tries straight away.
 * - **Bill reminders** ask Rust for bills inside the reminder window that have
 *   not yet been announced for that due date. Rust remembers what it showed,
 *   so reopening the app or checking hourly never repeats a reminder.
 *
 * Neither runs while this computer is connected to someone else's budget. The
 * SimpleFIN connection and the reminders both belong to the budget on this
 * computer, which is not the one in use then: syncing would import into a
 * budget nobody is looking at, and reminding would announce its bills as
 * though they were the shared budget's. The computer hosting the shared budget
 * runs both for it.
 */
import { onBeforeUnmount, watch, type Ref } from 'vue';
import * as api from '../services/api';
import { isSyncDue } from '../services/simplefin';
import { isConnectedToHost } from '../lib/rpc';

const HOUR_MS = 60 * 60 * 1000;

/** How often the checks run while the app is open. */
export const CHECK_EVERY_MS = HOUR_MS;
/** How long after a failed automatic sync before the next attempt; doubles each time. */
export const FIRST_RETRY_MS = HOUR_MS;
export const LONGEST_RETRY_MS = 12 * HOUR_MS;

export interface ReminderPrefs {
  upcomingBills: boolean;
  reminderDays: number;
  showAmount: boolean;
}

/** The reminder preferences saved by Settings, with its defaults. */
export function readReminderPrefs(): ReminderPrefs {
  const defaults: ReminderPrefs = { upcomingBills: true, reminderDays: 3, showAmount: true };
  try {
    const raw = globalThis.localStorage?.getItem('indibudget-settings');
    const saved = raw ? JSON.parse(raw)?.notifications : null;
    if (!saved) return defaults;
    const days = Number(saved.reminderDays);
    return {
      upcomingBills: saved.upcomingBills !== false,
      reminderDays: Number.isFinite(days) && days > 0 ? days : defaults.reminderDays,
      showAmount: saved.showAmount !== false,
    };
  } catch {
    return defaults;
  }
}

export interface BackgroundCheckOptions {
  now?: () => number;
  isOnline?: () => boolean;
  isConnectedElsewhere?: () => boolean;
  reminderPrefs?: () => ReminderPrefs;
}

export function createBackgroundChecks(options: BackgroundCheckOptions = {}) {
  const now = options.now ?? (() => Date.now());
  const isOnline =
    options.isOnline ?? (() => typeof navigator === 'undefined' || navigator.onLine !== false);
  const isConnectedElsewhere = options.isConnectedElsewhere ?? isConnectedToHost;
  const reminderPrefs = options.reminderPrefs ?? readReminderPrefs;

  let timer: ReturnType<typeof setInterval> | null = null;
  let running = false;
  let retryAt = 0;
  let retryDelay = FIRST_RETRY_MS;
  let failing = false;

  async function syncIfDue() {
    // Offline is not a failure worth recording; just wait for the network.
    if (!isOnline() || now() < retryAt) return;
    let status;
    try {
      status = await api.simplefinStatus();
    } catch {
      return; // the budget is locked or not open yet; next check will see
    }
    if (!isSyncDue(status, new Date(now()))) return;
    try {
      await api.simplefinSync(true);
      failing = false;
      retryAt = 0;
      retryDelay = FIRST_RETRY_MS;
    } catch (e) {
      // Settings shows the failure Rust recorded; here, say it once per spell.
      if (!failing) console.warn('Automatic bank sync failed; it will be tried again later.', e);
      failing = true;
      retryAt = now() + retryDelay;
      retryDelay = Math.min(retryDelay * 2, LONGEST_RETRY_MS);
    }
  }

  async function remindIfEnabled() {
    const prefs = reminderPrefs();
    if (!prefs.upcomingBills) return;
    try {
      await api.checkAndSendNotifications(prefs.reminderDays, prefs.showAmount, true);
    } catch {
      // A reminder missed this hour is asked for again at the next check.
    }
  }

  async function tick() {
    if (running || isConnectedElsewhere()) return;
    running = true;
    try {
      await syncIfDue();
      await remindIfEnabled();
    } finally {
      running = false;
    }
  }

  function onOnline() {
    retryAt = 0;
    void tick();
  }

  function start() {
    if (timer) return;
    void tick();
    timer = setInterval(() => void tick(), CHECK_EVERY_MS);
    globalThis.addEventListener?.('online', onOnline);
  }

  function stop() {
    if (timer) clearInterval(timer);
    timer = null;
    globalThis.removeEventListener?.('online', onOnline);
  }

  return { start, stop, tick };
}

/** Run the background checks for as long as `ready` is true. */
export function useBackgroundChecks(ready: Ref<boolean>) {
  const checks = createBackgroundChecks();
  watch(ready, (isReady) => (isReady ? checks.start() : checks.stop()), { immediate: true });
  onBeforeUnmount(checks.stop);
  return checks;
}
