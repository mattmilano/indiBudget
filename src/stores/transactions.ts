import { defineStore } from 'pinia';
import { ref, computed, watch } from 'vue';
import type {
  Transaction,
  CreateTransactionRequest,
  TransactionFilter,
  PostedTotals,
} from '../types';
import * as api from '../services/api';
import { useMultiUserStore } from './multiuser';

/** What the Transactions screen is showing: which rows, and which slice. */
export interface PageQuery {
  filter: TransactionFilter;
  offset: number;
  limit: number;
}

const NO_TOTALS: PostedTotals = { income: '0', expenses: '0', net: '0' };

/**
 * Transactions, as two views of the same rows.
 *
 * `transactions` is a whole list for the screens that total or group a
 * bounded set — the dashboard's month, the payees screen, reconciliation.
 * `page` is one page of the Transactions screen, whose figures the host works
 * out over every matching row so that only the page has to travel.
 *
 * Both are private financial data. They are emptied whenever whose budget is
 * on screen, or what this person may see of it, changes (`sessionEpoch`), and
 * whenever a refresh is refused — a refusal may mean access was narrowed, and
 * the rows from before it are exactly what may no longer be shown. A reply to
 * a request sent under an earlier session, or overtaken by a newer request,
 * is dropped rather than put back on screen.
 */
export const useTransactionsStore = defineStore('transactions', () => {
  const multiuser = useMultiUserStore();

  const transactions = ref<Transaction[]>([]);
  const loading = ref(false);
  const error = ref<string | null>(null);
  const filter = ref<TransactionFilter>({});

  const page = ref<Transaction[]>([]);
  const pageQuery = ref<PageQuery | null>(null);
  const pageTotalCount = ref(0);
  const pageUncategorizedCount = ref(0);
  const pageTotals = ref<PostedTotals>({ ...NO_TOTALS });
  const pageLoading = ref(false);
  /** Whether `page` holds an answer for the current `pageQuery` yet. */
  const pageLoaded = ref(false);

  // Only the newest request of each kind may land; see `isCurrent`.
  let listRequest = 0;
  let pageRequest = 0;

  function clearList() {
    transactions.value = [];
  }

  function clearPage() {
    page.value = [];
    pageTotalCount.value = 0;
    pageUncategorizedCount.value = 0;
    pageTotals.value = { ...NO_TOTALS };
    pageLoaded.value = false;
  }

  /** Forget everything held, as when the session changes. */
  function clear() {
    listRequest += 1;
    pageRequest += 1;
    clearList();
    clearPage();
    loading.value = false;
    pageLoading.value = false;
    error.value = null;
  }

  watch(
    () => multiuser.sessionEpoch,
    () => clear()
  );

  const sortedTransactions = computed(() => {
    return [...transactions.value].sort((a, b) => {
      const dateA = new Date(a.date).getTime();
      const dateB = new Date(b.date).getTime();
      return dateB - dateA;
    });
  });

  const recentTransactions = computed(() => sortedTransactions.value.slice(0, 10));

  const transactionsByDate = computed(() => {
    const grouped: Record<string, Transaction[]> = {};
    for (const tx of transactions.value) {
      if (!grouped[tx.date]) {
        grouped[tx.date] = [];
      }
      grouped[tx.date].push(tx);
    }
    return grouped;
  });

  async function fetchTransactions(newFilter?: TransactionFilter) {
    if (newFilter) {
      filter.value = newFilter;
    }
    const epoch = multiuser.sessionEpoch;
    const request = ++listRequest;
    const isCurrent = () => epoch === multiuser.sessionEpoch && request === listRequest;

    loading.value = true;
    error.value = null;
    try {
      const result = await api.getTransactions(filter.value);
      if (!isCurrent()) return;
      transactions.value = result;
    } catch (e) {
      if (!isCurrent()) return;
      console.error('Failed to fetch transactions:', e);
      error.value = String(e);
      clearList();
    } finally {
      if (isCurrent()) loading.value = false;
    }
  }

  /**
   * Fetch one page of the Transactions screen.
   *
   * `quietly` keeps the rows on screen while a refresh is under way — for a
   * refresh prompted by someone else's change, which should not flash the
   * screen or cover a form the person has open.
   */
  async function fetchPage(query: PageQuery, { quietly = false } = {}) {
    const epoch = multiuser.sessionEpoch;
    const request = ++pageRequest;
    const isCurrent = () => epoch === multiuser.sessionEpoch && request === pageRequest;

    pageQuery.value = query;
    if (!quietly) pageLoading.value = true;
    error.value = null;
    try {
      const result = await api.getTransactionsPage(query.filter, query.offset, query.limit);
      if (!isCurrent()) return;
      page.value = result.rows;
      pageTotalCount.value = result.total_count;
      pageUncategorizedCount.value = result.uncategorized_count;
      pageTotals.value = result.totals;
      pageLoaded.value = true;
    } catch (e) {
      if (!isCurrent()) return;
      console.error('Failed to fetch transactions:', e);
      error.value = String(e);
      clearPage();
    } finally {
      if (isCurrent()) pageLoading.value = false;
    }
  }

  /** Fetch the page on screen again, keeping it visible meanwhile. */
  async function refreshPage() {
    if (pageQuery.value) await fetchPage(pageQuery.value, { quietly: true });
  }

  async function createTransaction(request: CreateTransactionRequest) {
    const epoch = multiuser.sessionEpoch;
    loading.value = true;
    error.value = null;
    try {
      const transaction = await api.createTransaction(request);
      if (epoch === multiuser.sessionEpoch) transactions.value.unshift(transaction);
      return transaction;
    } catch (e) {
      error.value = String(e);
      throw e;
    } finally {
      loading.value = false;
    }
  }

  /**
   * Save an edit. Transactions take no edit hold, so `expectedRowVersion` — the
   * version the form opened with — is the only thing that stops one person's
   * save silently replacing another's. A refusal is thrown to the caller.
   */
  async function updateTransaction(
    request: Partial<Transaction> & { id: string },
    expectedRowVersion?: number
  ) {
    const epoch = multiuser.sessionEpoch;
    loading.value = true;
    error.value = null;
    try {
      const updated = await api.updateTransaction(request, expectedRowVersion);
      if (epoch === multiuser.sessionEpoch) {
        for (const list of [transactions, page]) {
          const index = list.value.findIndex(t => t.id === updated.id);
          if (index !== -1) list.value[index] = updated;
        }
      }
      return updated;
    } catch (e) {
      error.value = String(e);
      throw e;
    } finally {
      loading.value = false;
    }
  }

  async function deleteTransaction(id: string) {
    loading.value = true;
    error.value = null;
    try {
      await api.deleteTransaction(id);
      transactions.value = transactions.value.filter(t => t.id !== id);
      page.value = page.value.filter(t => t.id !== id);
    } catch (e) {
      error.value = String(e);
      throw e;
    } finally {
      loading.value = false;
    }
  }

  function setFilter(newFilter: TransactionFilter) {
    filter.value = newFilter;
  }

  function clearFilter() {
    filter.value = {};
  }

  return {
    transactions,
    loading,
    error,
    filter,
    sortedTransactions,
    recentTransactions,
    transactionsByDate,
    page,
    pageQuery,
    pageTotalCount,
    pageUncategorizedCount,
    pageTotals,
    pageLoading,
    pageLoaded,
    fetchTransactions,
    fetchPage,
    refreshPage,
    createTransaction,
    updateTransaction,
    deleteTransaction,
    setFilter,
    clearFilter,
    clear,
  };
});
