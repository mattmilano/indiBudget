/**
 * Auto-sync and bill reminders, scheduled.
 *
 * The backend is mocked as a small model of what Rust does: a successful sync
 * moves `lastSync`, a failed one does not. These prove the schedule asks at
 * the right times — daily, weekly, never when disabled, never while offline —
 * and never twice for the same thing.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { SimpleFINStatus } from '../types';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

const simplefinStatus = vi.fn();
const simplefinSync = vi.fn();
const checkAndSendNotifications = vi.fn();
vi.mock('../services/api', () => ({
  simplefinStatus: (...a: unknown[]) => simplefinStatus(...a),
  simplefinSync: (...a: unknown[]) => simplefinSync(...a),
  checkAndSendNotifications: (...a: unknown[]) => checkAndSendNotifications(...a),
}));

const { createBackgroundChecks, CHECK_EVERY_MS, FIRST_RETRY_MS } = await import(
  '../composables/useBackgroundChecks'
);
const { isSyncDue } = await import('../services/simplefin');

const HOUR = 60 * 60 * 1000;
const START = Date.parse('2026-12-14T09:00:00Z');

let status: SimpleFINStatus;
let online: boolean;
let connectedElsewhere: boolean;
let reminders: { upcomingBills: boolean; reminderDays: number; showAmount: boolean };
let failSync: boolean;

function connected(overrides: Partial<SimpleFINStatus> = {}): SimpleFINStatus {
  return {
    connected: true,
    credentialStorage: 'keychain',
    lastSync: null,
    lastError: null,
    autoSync: true,
    syncInterval: 'daily',
    accountMappings: [],
    pendingReviews: 0,
    ...overrides,
  };
}

function checks() {
  return createBackgroundChecks({
    now: () => Date.now(),
    isOnline: () => online,
    isConnectedElsewhere: () => connectedElsewhere,
    reminderPrefs: () => reminders,
  });
}

async function settle() {
  await vi.advanceTimersByTimeAsync(0);
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(START);
  online = true;
  connectedElsewhere = false;
  failSync = false;
  reminders = { upcomingBills: true, reminderDays: 3, showAmount: true };
  status = connected();
  simplefinStatus.mockReset().mockImplementation(async () => ({ ...status }));
  simplefinSync.mockReset().mockImplementation(async () => {
    if (failSync) throw new Error('indiBudget could not reach SimpleFIN.');
    status = { ...status, lastSync: new Date(Date.now()).toISOString() };
    return { skipped: false };
  });
  checkAndSendNotifications.mockReset().mockResolvedValue(0);
  vi.spyOn(console, 'warn').mockImplementation(() => {});
});

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('isSyncDue', () => {
  const now = new Date(START);
  const ago = (hours: number) => new Date(START - hours * HOUR).toISOString();

  it('is due daily after 24 hours and weekly after 7 days', () => {
    expect(isSyncDue(connected({ lastSync: ago(23) }), now)).toBe(false);
    expect(isSyncDue(connected({ lastSync: ago(24) }), now)).toBe(true);
    expect(isSyncDue(connected({ syncInterval: 'weekly', lastSync: ago(6 * 24) }), now)).toBe(false);
    expect(isSyncDue(connected({ syncInterval: 'weekly', lastSync: ago(7 * 24) }), now)).toBe(true);
  });

  it('is never due when disabled, manual, or not connected', () => {
    expect(isSyncDue(connected({ autoSync: false }), now)).toBe(false);
    expect(isSyncDue(connected({ syncInterval: 'manual' }), now)).toBe(false);
    expect(isSyncDue(connected({ connected: false }), now)).toBe(false);
  });
});

describe('scheduled auto-sync', () => {
  it('daily: syncs on opening, then once a day however often it checks', async () => {
    const c = checks();
    c.start();
    await settle();
    expect(simplefinSync).toHaveBeenCalledTimes(1);
    expect(simplefinSync).toHaveBeenCalledWith(true);

    await vi.advanceTimersByTimeAsync(23 * HOUR);
    expect(simplefinSync).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(CHECK_EVERY_MS);
    expect(simplefinSync).toHaveBeenCalledTimes(2);
    c.stop();
  });

  it('weekly: waits seven days between syncs', async () => {
    status = connected({ syncInterval: 'weekly', lastSync: new Date(START - 2 * 24 * HOUR).toISOString() });
    const c = checks();
    c.start();
    await settle();
    expect(simplefinSync).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(4 * 24 * HOUR);
    expect(simplefinSync).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(24 * HOUR);
    expect(simplefinSync).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(6 * 24 * HOUR);
    expect(simplefinSync).toHaveBeenCalledTimes(1);
    c.stop();
  });

  it('disabled: never syncs', async () => {
    status = connected({ autoSync: false });
    const c = checks();
    c.start();
    await vi.advanceTimersByTimeAsync(30 * 24 * HOUR);
    expect(simplefinSync).not.toHaveBeenCalled();
    c.stop();
  });

  it('offline: does not try, then syncs once when the network returns', async () => {
    online = false;
    const c = checks();
    c.start();
    await vi.advanceTimersByTimeAsync(5 * HOUR);
    expect(simplefinSync).not.toHaveBeenCalled();

    online = true;
    await vi.advanceTimersByTimeAsync(CHECK_EVERY_MS);
    expect(simplefinSync).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(5 * HOUR);
    expect(simplefinSync).toHaveBeenCalledTimes(1);
    c.stop();
  });

  it('a failed sync keeps it due, backs off, and warns only once', async () => {
    failSync = true;
    const c = checks();
    c.start();
    await settle();
    expect(simplefinSync).toHaveBeenCalledTimes(1);
    expect(status.lastSync).toBeNull();

    // Within the first back-off: no retry.
    await vi.advanceTimersByTimeAsync(FIRST_RETRY_MS - 1);
    expect(simplefinSync).toHaveBeenCalledTimes(1);
    // Then retries at 1h; the back-off doubles, so the next is at 3h, not 2h.
    await vi.advanceTimersByTimeAsync(1);
    expect(simplefinSync).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(CHECK_EVERY_MS);
    expect(simplefinSync).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(CHECK_EVERY_MS);
    expect(simplefinSync).toHaveBeenCalledTimes(3);
    expect(console.warn).toHaveBeenCalledTimes(1);

    failSync = false;
    await vi.advanceTimersByTimeAsync(4 * CHECK_EVERY_MS);
    expect(simplefinSync).toHaveBeenCalledTimes(4);
    expect(status.lastSync).not.toBeNull();
    await vi.advanceTimersByTimeAsync(10 * HOUR);
    expect(simplefinSync).toHaveBeenCalledTimes(4);
    c.stop();
  });

  it('overlapping checks do not sync twice', async () => {
    let finish!: () => void;
    simplefinSync.mockImplementation(
      () =>
        new Promise((resolve) => {
          finish = () => {
            status = { ...status, lastSync: new Date(Date.now()).toISOString() };
            resolve({ skipped: false });
          };
        })
    );
    const c = checks();
    void c.tick();
    void c.tick();
    await settle();
    void c.tick();
    await settle();
    expect(simplefinSync).toHaveBeenCalledTimes(1);
    finish();
    await settle();
    await c.tick();
    expect(simplefinSync).toHaveBeenCalledTimes(1);
  });

  it("does nothing while connected to someone else's budget", async () => {
    connectedElsewhere = true;
    const c = checks();
    c.start();
    await vi.advanceTimersByTimeAsync(3 * 24 * HOUR);
    expect(simplefinStatus).not.toHaveBeenCalled();
    expect(simplefinSync).not.toHaveBeenCalled();
    expect(checkAndSendNotifications).not.toHaveBeenCalled();
    c.stop();
  });
});

describe('scheduled bill reminders', () => {
  it('asks only for reminders not yet announced, with the saved preferences', async () => {
    reminders = { upcomingBills: true, reminderDays: 5, showAmount: false };
    const c = checks();
    c.start();
    await settle();
    expect(checkAndSendNotifications).toHaveBeenCalledWith(5, false, true);
    c.stop();
  });

  it('does not ask when bill reminders are turned off', async () => {
    reminders = { ...reminders, upcomingBills: false };
    const c = checks();
    c.start();
    await vi.advanceTimersByTimeAsync(2 * 24 * HOUR);
    expect(checkAndSendNotifications).not.toHaveBeenCalled();
    c.stop();
  });

  it('stops checking when stopped', async () => {
    const c = checks();
    c.start();
    await settle();
    c.stop();
    const calls = checkAndSendNotifications.mock.calls.length;
    await vi.advanceTimersByTimeAsync(5 * HOUR);
    expect(checkAndSendNotifications.mock.calls.length).toBe(calls);
  });
});
