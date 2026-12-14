import { defineStore } from 'pinia';
import { ref, computed } from 'vue';
import type { Account, CreateAccountRequest } from '../types';
import * as api from '../services/api';
import { guardSession } from './sessionGuard';

export const useAccountsStore = defineStore('accounts', () => {
  const accounts = ref<Account[]>([]);
  const loading = ref(false);
  const error = ref<string | null>(null);
  /**
   * True once the accounts on screen were read in full in this session. False
   * while nothing has been read yet, and after a refusal — someone without
   * Money access then sees no accounts, which is not the same as having none.
   */
  const loaded = ref(false);

  const session = guardSession(() => {
    accounts.value = [];
    loaded.value = false;
    loading.value = false;
    error.value = null;
  });

  const totalBalance = computed(() => {
    return accounts.value.reduce((sum, acc) => {
      const balance = parseFloat(acc.balance) || 0;
      return acc.account_type === 'credit_card' || acc.account_type === 'loan'
        ? sum - balance
        : sum + balance;
    }, 0);
  });

  const activeAccounts = computed(() => accounts.value.filter(a => a.is_active));

  const accountsById = computed(() => {
    return accounts.value.reduce((map, acc) => {
      map[acc.id] = acc;
      return map;
    }, {} as Record<string, Account>);
  });

  async function fetchAccounts() {
    const epoch = session.epoch();
    loading.value = true;
    error.value = null;
    try {
      const result = await api.getAccounts();
      if (!session.isCurrent(epoch)) return;
      accounts.value = result;
      loaded.value = true;
    } catch (e) {
      if (!session.isCurrent(epoch)) return;
      console.error('Failed to fetch accounts:', e);
      // A refused read — no access, a locked budget, a lost host — leaves
      // nothing behind: keeping the last answer would go on showing balances
      // this person may no longer see.
      accounts.value = [];
      loaded.value = false;
      error.value = String(e);
    } finally {
      if (session.isCurrent(epoch)) loading.value = false;
    }
  }

  async function createAccount(request: CreateAccountRequest) {
    const epoch = session.epoch();
    loading.value = true;
    error.value = null;
    try {
      const account = await api.createAccount(request);
      if (session.isCurrent(epoch)) accounts.value.push(account);
      return account;
    } catch (e) {
      if (session.isCurrent(epoch)) error.value = String(e);
      throw e;
    } finally {
      if (session.isCurrent(epoch)) loading.value = false;
    }
  }

  /**
   * Save an edit. `expectedRowVersion` is the version the form opened with; if
   * the account has moved on since, the save is refused and thrown to the
   * caller, which keeps the form open rather than overwriting the other change.
   */
  async function updateAccount(
    request: Partial<Account> & { id: string },
    expectedRowVersion?: number
  ) {
    const epoch = session.epoch();
    loading.value = true;
    error.value = null;
    try {
      const updated = await api.updateAccount(request, expectedRowVersion);
      if (!session.isCurrent(epoch)) return updated;
      const index = accounts.value.findIndex(a => a.id === updated.id);
      if (index !== -1) {
        accounts.value[index] = updated;
      }
      return updated;
    } catch (e) {
      if (session.isCurrent(epoch)) error.value = String(e);
      throw e;
    } finally {
      if (session.isCurrent(epoch)) loading.value = false;
    }
  }

  async function deleteAccount(id: string) {
    const epoch = session.epoch();
    loading.value = true;
    error.value = null;
    try {
      await api.deleteAccount(id);
      if (session.isCurrent(epoch)) accounts.value = accounts.value.filter(a => a.id !== id);
    } catch (e) {
      if (session.isCurrent(epoch)) error.value = String(e);
      throw e;
    } finally {
      if (session.isCurrent(epoch)) loading.value = false;
    }
  }

  return {
    accounts,
    loading,
    error,
    loaded,
    totalBalance,
    activeAccounts,
    accountsById,
    fetchAccounts,
    createAccount,
    updateAccount,
    deleteAccount,
  };
});
