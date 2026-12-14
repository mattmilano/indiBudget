/**
 * The transactions store as part of the privacy work.
 *
 * Rows from one session must never be shown in the next: a change of session
 * empties the store, a slow reply from before it is dropped, and a refused
 * refresh leaves nothing behind rather than the rows from before the refusal.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { createPinia, setActivePinia } from 'pinia';
import { nextTick } from 'vue';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));

const getTransactions = vi.fn();
const getTransactionsPage = vi.fn();
vi.mock('../services/api', () => ({
  getTransactions: (...a: unknown[]) => getTransactions(...a),
  getTransactionsPage: (...a: unknown[]) => getTransactionsPage(...a),
}));

const { useTransactionsStore } = await import('../stores/transactions');
const { useMultiUserStore } = await import('../stores/multiuser');

function row(id: string, overrides: Record<string, unknown> = {}) {
  return {
    id,
    account_id: 'a1',
    transaction_type: 'expense',
    amount: '10.00',
    date: '2026-11-01',
    description: id,
    status: 'cleared',
    is_split: false,
    created_at: '',
    updated_at: '',
    row_version: 1,
    ...overrides,
  };
}

function pageOf(ids: string[]) {
  return {
    rows: ids.map((id) => row(id)),
    total_count: ids.length,
    uncategorized_count: 0,
    totals: { income: '0', expenses: '10.00', net: '-10.00' },
    offset: 0,
    limit: 50,
  };
}

/** A reply the test releases when it chooses. */
function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const query = { filter: {}, offset: 0, limit: 50 };

beforeEach(() => {
  setActivePinia(createPinia());
  getTransactions.mockReset();
  getTransactionsPage.mockReset();
});

describe('transactions store', () => {
  it('empties itself when the session changes', async () => {
    const store = useTransactionsStore();
    const multiuser = useMultiUserStore();
    getTransactions.mockResolvedValueOnce([row('t1')]);
    getTransactionsPage.mockResolvedValueOnce(pageOf(['t1']));
    await store.fetchTransactions({});
    await store.fetchPage(query);
    expect(store.transactions).toHaveLength(1);
    expect(store.page).toHaveLength(1);

    multiuser.sessionEpoch += 1;
    await nextTick();

    expect(store.transactions).toEqual([]);
    expect(store.page).toEqual([]);
    expect(store.pageTotalCount).toBe(0);
    expect(store.pageTotals).toEqual({ income: '0', expenses: '0', net: '0' });
    expect(store.pageLoaded).toBe(false);
  });

  it('drops a reply to a request sent under an earlier session', async () => {
    const store = useTransactionsStore();
    const multiuser = useMultiUserStore();
    const slowList = deferred<unknown[]>();
    const slowPage = deferred<unknown>();
    getTransactions.mockReturnValueOnce(slowList.promise);
    getTransactionsPage.mockReturnValueOnce(slowPage.promise);
    const listing = store.fetchTransactions({});
    const paging = store.fetchPage(query);

    // Access is narrowed while the requests are still out.
    multiuser.sessionEpoch += 1;
    await nextTick();
    slowList.resolve([row('secret')]);
    slowPage.resolve(pageOf(['secret']));
    await Promise.all([listing, paging]);

    expect(store.transactions).toEqual([]);
    expect(store.page).toEqual([]);
    expect(store.pageLoaded).toBe(false);
  });

  it('keeps nothing from before a refused refresh', async () => {
    const store = useTransactionsStore();
    getTransactions.mockResolvedValueOnce([row('t1')]);
    getTransactionsPage.mockResolvedValueOnce(pageOf(['t1', 't2']));
    await store.fetchTransactions({});
    await store.fetchPage(query);

    getTransactions.mockRejectedValueOnce(new Error('Alex needs read access to Money.'));
    getTransactionsPage.mockRejectedValueOnce(new Error('Alex needs read access to Money.'));
    await store.fetchTransactions();
    await store.refreshPage();

    expect(store.transactions).toEqual([]);
    expect(store.page).toEqual([]);
    expect(store.pageTotalCount).toBe(0);
    expect(store.error).toContain('needs read access');
  });

  it('lets only the newest page request land', async () => {
    const store = useTransactionsStore();
    const first = deferred<unknown>();
    const second = deferred<unknown>();
    getTransactionsPage.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);

    const older = store.fetchPage({ ...query, offset: 0 });
    const newer = store.fetchPage({ ...query, offset: 50 });
    second.resolve(pageOf(['page-two']));
    await newer;
    first.resolve(pageOf(['page-one']));
    await older;

    expect(store.page.map((t) => t.id)).toEqual(['page-two']);
    expect(store.pageQuery?.offset).toBe(50);
  });

  it('refreshes the page on screen quietly, keeping it visible meanwhile', async () => {
    const store = useTransactionsStore();
    getTransactionsPage.mockResolvedValueOnce(pageOf(['t1']));
    await store.fetchPage(query);

    const later = deferred<unknown>();
    getTransactionsPage.mockReturnValueOnce(later.promise);
    const refreshing = store.refreshPage();
    expect(store.pageLoading).toBe(false);
    expect(store.page.map((t) => t.id)).toEqual(['t1']);
    expect(getTransactionsPage).toHaveBeenLastCalledWith({}, 0, 50);

    later.resolve(pageOf(['t1', 't2']));
    await refreshing;
    expect(store.page.map((t) => t.id)).toEqual(['t1', 't2']);
  });
});

describe('posted totals', () => {
  it('counts a split once, through its parts, and a void not at all', async () => {
    const { postedTotals } = await import('../utils/posted');
    const totals = postedTotals([
      row('parent', { amount: '70.00', is_split: true }),
      row('part-1', { amount: '30.00', parent_transaction_id: 'parent' }),
      row('part-2', { amount: '40.00', parent_transaction_id: 'parent' }),
      row('void', { amount: '25.00', status: 'void' }),
      row('pay', { amount: '100.10', transaction_type: 'income' }),
      row('move', { amount: '500.00', transaction_type: 'transfer' }),
    ] as never);
    expect(totals.expenses.toFixed(2)).toBe('70.00');
    expect(totals.income.toFixed(2)).toBe('100.10');
    expect(totals.net.toFixed(2)).toBe('30.10');
  });
});
