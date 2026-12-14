/**
 * Stores holding budget data, as a change of access experiences them.
 *
 * When someone's access is narrowed while their window is open, nothing read
 * under the old access may stay on screen: not what the stores already hold,
 * not a reply to a request sent before the change that arrives after it, and
 * not the last answer kept because a later read was refused.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { createPinia, setActivePinia } from 'pinia';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));

const api = {
  getAccounts: vi.fn(),
  getBudgets: vi.fn(),
  getBudgetStatus: vi.fn(),
  getCategories: vi.fn(),
  getCalendarEvents: vi.fn(),
  getUpcomingRecurring: vi.fn(),
  createAccount: vi.fn(),
  newsCatchUp: vi.fn(),
};
vi.mock('../services/api', () =>
  Object.fromEntries(
    Object.entries(api).map(([name, fn]) => [name, (...a: unknown[]) => fn(...a)])
  )
);

const { BoundaryError } = await import('../lib/rpc');
const { useMultiUserStore } = await import('../stores/multiuser');
const { useAccountsStore } = await import('../stores/accounts');
const { useBudgetsStore } = await import('../stores/budgets');
const { useCategoriesStore } = await import('../stores/categories');
const { useCalendarStore } = await import('../stores/calendar');

function denied(area: string) {
  return new BoundaryError({
    status: 'err',
    error: { kind: 'denied', actor: 'Sam', area, needed: 'read', held: 'none' },
    sentence: `Sam needs read access to ${area} to do that, but currently has no access.`,
  });
}

/** A reply that arrives only when the test says so. */
function later<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/** The host says someone's access changed, as it would on the beat. */
async function accessChanged() {
  api.newsCatchUp.mockResolvedValueOnce({
    status: 'notices',
    notices: [{ kind: 'people_changed' }],
    mark: { run: 'r', seq: 1 },
  });
  await useMultiUserStore().catchUp();
}

const account = { id: 'a1', name: 'Joint current', account_type: 'checking', balance: '2400.00' };
const budgetStatus = { budget: { id: 'b1', amount: '300.00' }, spent: '120.00', is_over_budget: false };
const category = { id: 'c1', name: 'Groceries', category_type: 'expense', is_active: true };
const event = { date: '2026-12-01', amount: '55.00', transaction_type: 'expense' };
const upcoming = { recurring: { id: 'r1', transaction_type: 'expense' }, next_date: '2026-12-20' };

beforeEach(() => {
  setActivePinia(createPinia());
  Object.values(api).forEach((fn) => fn.mockReset());
  api.getAccounts.mockResolvedValue([account]);
  api.getBudgets.mockResolvedValue([budgetStatus.budget]);
  api.getBudgetStatus.mockResolvedValue([budgetStatus]);
  api.getCategories.mockResolvedValue([category]);
  api.getCalendarEvents.mockResolvedValue([event]);
  api.getUpcomingRecurring.mockResolvedValue([upcoming]);
});

describe('switching from full to restricted access without restarting', () => {
  it('shows nothing the restricted person may not see, even from a late reply', async () => {
    const accounts = useAccountsStore();
    const budgets = useBudgetsStore();
    const categories = useCategoriesStore();

    // Full access: everything is on screen.
    await Promise.all([
      accounts.fetchAccounts(),
      budgets.fetchBudgetStatus(),
      categories.fetchCategories(),
    ]);
    expect(accounts.accounts).toHaveLength(1);
    expect(accounts.loaded).toBe(true);

    // A refresh is sent under full access, and is slow to come back.
    const slow = later<unknown[]>();
    api.getAccounts.mockReturnValueOnce(slow.promise);
    const inFlight = accounts.fetchAccounts();

    // The administrator takes Money away. The stores empty at once.
    await accessChanged();
    expect(accounts.accounts).toEqual([]);
    expect(budgets.budgetStatus).toEqual([]);
    expect(categories.categories).toEqual([]);

    // The screen re-reads under the new access: Money is refused, the rest
    // is allowed.
    api.getAccounts.mockRejectedValueOnce(denied('Money'));
    await Promise.all([
      accounts.fetchAccounts(),
      budgets.fetchBudgetStatus(),
      categories.fetchCategories(),
    ]);

    // Then the reply from before the change finally lands.
    slow.resolve([account]);
    await inFlight;

    expect(accounts.accounts).toEqual([]);
    expect(accounts.loaded).toBe(false);
    expect(accounts.error).toContain('needs read access to Money');
    expect(accounts.totalBalance).toBe(0);
    expect(budgets.budgetStatus).toHaveLength(1);
    expect(categories.categories).toHaveLength(1);
  });

  it('a late failure from the old session does not touch the new one', async () => {
    const accounts = useAccountsStore();
    const slow = later<unknown[]>();
    api.getAccounts.mockReturnValueOnce(slow.promise);
    const inFlight = accounts.fetchAccounts();

    await accessChanged();
    await accounts.fetchAccounts();
    expect(accounts.accounts).toHaveLength(1);

    slow.reject(new Error('the old host went away'));
    await inFlight;
    expect(accounts.accounts).toHaveLength(1);
    expect(accounts.error).toBeNull();
    expect(accounts.loading).toBe(false);
  });

  it('a save answered after the switch is not added to the new session', async () => {
    const accounts = useAccountsStore();
    api.getAccounts.mockResolvedValueOnce([]);
    await accounts.fetchAccounts();

    const slow = later<unknown>();
    api.createAccount.mockReturnValueOnce(slow.promise);
    const saving = accounts.createAccount({ name: 'Savings', account_type: 'savings' } as never);

    await accessChanged();
    slow.resolve({ ...account, id: 'a2' });

    // The caller still hears that it was saved; the screen does not show it.
    await expect(saving).resolves.toMatchObject({ id: 'a2' });
    expect(accounts.accounts).toEqual([]);
  });
});

describe.each([
  {
    name: 'accounts',
    read: () => useAccountsStore().fetchAccounts(),
    held: () => useAccountsStore().accounts,
    mock: () => api.getAccounts,
  },
  {
    name: 'budgets',
    read: () => useBudgetsStore().fetchBudgets(),
    held: () => useBudgetsStore().budgets,
    mock: () => api.getBudgets,
  },
  {
    name: 'budget status',
    read: () => useBudgetsStore().fetchBudgetStatus(),
    held: () => useBudgetsStore().budgetStatus,
    mock: () => api.getBudgetStatus,
  },
  {
    name: 'categories',
    read: () => useCategoriesStore().fetchCategories(),
    held: () => useCategoriesStore().categories,
    mock: () => api.getCategories,
  },
  {
    name: 'calendar events',
    read: () => useCalendarStore().fetchCalendarEvents('2026-12-01', '2026-12-31'),
    held: () => useCalendarStore().events,
    mock: () => api.getCalendarEvents,
  },
  {
    name: 'upcoming recurring',
    read: () => useCalendarStore().fetchUpcomingRecurring(30),
    held: () => useCalendarStore().upcomingRecurring,
    mock: () => api.getUpcomingRecurring,
  },
])('the $name store', ({ read, held, mock }) => {
  it('empties when the session changes', async () => {
    await read();
    expect(held()).toHaveLength(1);
    useMultiUserStore().sessionEpoch += 1;
    expect(held()).toEqual([]);
  });

  it('drops a reply to a request sent under an earlier session', async () => {
    const slow = later<unknown[]>();
    mock().mockReturnValueOnce(slow.promise);
    const inFlight = read();
    useMultiUserStore().sessionEpoch += 1;
    slow.resolve([{}]);
    await inFlight;
    expect(held()).toEqual([]);
  });

  it.each([
    ['denied', denied('Money')],
    ['locked', new Error('The budget is locked. Unlock it to continue.')],
    ['lost', new Error('The connection to the host was lost. Nothing here can be shown until you sign in again from Sharing.')],
  ])('clears rather than keeps old records when a refresh is refused (%s)', async (_kind, refusal) => {
    await read();
    expect(held()).toHaveLength(1);
    mock().mockRejectedValueOnce(refusal);
    await read();
    expect(held()).toEqual([]);
  });
});
