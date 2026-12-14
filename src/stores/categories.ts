import { defineStore } from 'pinia';
import { ref, computed } from 'vue';
import type { Category, CreateCategoryRequest } from '../types';
import * as api from '../services/api';
import { guardSession } from './sessionGuard';

export const useCategoriesStore = defineStore('categories', () => {
  const categories = ref<Category[]>([]);
  const loading = ref(false);
  const error = ref<string | null>(null);

  const session = guardSession(() => {
    categories.value = [];
    loading.value = false;
    error.value = null;
  });

  const incomeCategories = computed(() =>
    categories.value.filter(c => c.category_type === 'income' && c.is_active)
  );

  const expenseCategories = computed(() =>
    categories.value.filter(c => c.category_type === 'expense' && c.is_active)
  );

  const categoriesById = computed(() => {
    return categories.value.reduce((map, cat) => {
      map[cat.id] = cat;
      return map;
    }, {} as Record<string, Category>);
  });

  async function fetchCategories() {
    const epoch = session.epoch();
    loading.value = true;
    error.value = null;
    try {
      const result = await api.getCategories();
      if (!session.isCurrent(epoch)) return;
      categories.value = result;
    } catch (e) {
      if (!session.isCurrent(epoch)) return;
      // A refused read leaves nothing behind rather than the last answer,
      // which may hold records this person may no longer see.
      categories.value = [];
      error.value = String(e);
    } finally {
      if (session.isCurrent(epoch)) loading.value = false;
    }
  }

  async function createCategory(request: CreateCategoryRequest) {
    const epoch = session.epoch();
    loading.value = true;
    error.value = null;
    try {
      const category = await api.createCategory(request);
      if (session.isCurrent(epoch)) categories.value.push(category);
      return category;
    } catch (e) {
      if (session.isCurrent(epoch)) error.value = String(e);
      throw e;
    } finally {
      if (session.isCurrent(epoch)) loading.value = false;
    }
  }

  function getCategoryById(id: string): Category | undefined {
    return categoriesById.value[id];
  }

  return {
    categories,
    loading,
    error,
    incomeCategories,
    expenseCategories,
    categoriesById,
    fetchCategories,
    createCategory,
    getCategoryById,
  };
});
