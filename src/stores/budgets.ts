import { defineStore } from 'pinia';
import { ref, computed } from 'vue';
import type { Budget, CreateBudgetRequest, BudgetStatus } from '../types';
import * as api from '../services/api';
import { guardSession } from './sessionGuard';

type UpdateBudgetPayload = Partial<Budget> & { id: string };

export const useBudgetsStore = defineStore('budgets', () => {
  const budgets = ref<Budget[]>([]);
  const budgetStatus = ref<BudgetStatus[]>([]);
  const loading = ref(false);
  const error = ref<string | null>(null);

  const session = guardSession(() => {
    budgets.value = [];
    budgetStatus.value = [];
    loading.value = false;
    error.value = null;
  });

  const activeBudgets = computed(() => budgets.value.filter(b => b.is_active));

  const overBudgetItems = computed(() =>
    budgetStatus.value.filter(s => s.is_over_budget)
  );

  const totalBudgeted = computed(() => {
    return budgetStatus.value.reduce((sum, s) => {
      return sum + (parseFloat(s.budget.amount) || 0);
    }, 0);
  });

  const totalSpent = computed(() => {
    return budgetStatus.value.reduce((sum, s) => {
      return sum + (parseFloat(s.spent) || 0);
    }, 0);
  });

  async function fetchBudgets() {
    const epoch = session.epoch();
    loading.value = true;
    error.value = null;
    try {
      const result = await api.getBudgets();
      if (!session.isCurrent(epoch)) return;
      budgets.value = result;
    } catch (e) {
      if (!session.isCurrent(epoch)) return;
      // A refused read leaves nothing behind rather than the last answer,
      // which may hold records this person may no longer see.
      budgets.value = [];
      error.value = String(e);
    } finally {
      if (session.isCurrent(epoch)) loading.value = false;
    }
  }

  async function fetchBudgetStatus(asOfDate?: string) {
    const epoch = session.epoch();
    loading.value = true;
    error.value = null;
    try {
      const result = await api.getBudgetStatus(asOfDate);
      if (!session.isCurrent(epoch)) return;
      budgetStatus.value = result;
    } catch (e) {
      if (!session.isCurrent(epoch)) return;
      // A refused read leaves nothing behind rather than the last answer,
      // which may hold records this person may no longer see.
      budgetStatus.value = [];
      error.value = String(e);
    } finally {
      if (session.isCurrent(epoch)) loading.value = false;
    }
  }

  async function createBudget(request: CreateBudgetRequest) {
    const epoch = session.epoch();
    loading.value = true;
    error.value = null;
    try {
      const budget = await api.createBudget(request);
      if (!session.isCurrent(epoch)) return budget;
      budgets.value.push(budget);
      await fetchBudgetStatus();
      return budget;
    } catch (e) {
      if (session.isCurrent(epoch)) error.value = String(e);
      throw e;
    } finally {
      if (session.isCurrent(epoch)) loading.value = false;
    }
  }

  /**
   * Save an edit. `expectedRowVersion` is the version the form opened with; if
   * the budget has moved on since, the save is refused and thrown to the
   * caller, which keeps the form open rather than overwriting the other change.
   */
  async function updateBudget(request: UpdateBudgetPayload, expectedRowVersion?: number) {
    const epoch = session.epoch();
    loading.value = true;
    error.value = null;
    try {
      const budget = await api.updateBudget(request, expectedRowVersion);
      if (!session.isCurrent(epoch)) return budget;
      const index = budgets.value.findIndex(b => b.id === budget.id);
      if (index !== -1) {
        budgets.value[index] = budget;
      }
      await fetchBudgetStatus();
      return budget;
    } catch (e) {
      if (session.isCurrent(epoch)) error.value = String(e);
      throw e;
    } finally {
      if (session.isCurrent(epoch)) loading.value = false;
    }
  }

  async function deleteBudget(id: string) {
    const epoch = session.epoch();
    loading.value = true;
    error.value = null;
    try {
      await api.deleteBudget(id);
      if (!session.isCurrent(epoch)) return;
      budgets.value = budgets.value.filter(b => b.id !== id);
      await fetchBudgetStatus();
    } catch (e) {
      if (session.isCurrent(epoch)) error.value = String(e);
      throw e;
    } finally {
      if (session.isCurrent(epoch)) loading.value = false;
    }
  }

  return {
    budgets,
    budgetStatus,
    loading,
    error,
    activeBudgets,
    overBudgetItems,
    totalBudgeted,
    totalSpent,
    fetchBudgets,
    fetchBudgetStatus,
    createBudget,
    updateBudget,
    deleteBudget,
  };
});
