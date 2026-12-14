<script setup lang="ts">
import { ref, onMounted, computed } from 'vue';
import { useCategoriesStore } from '../stores';
import type { Category, CreateCategoryRequest } from '../types';
import ConfirmDialog from '../components/ConfirmDialog.vue';
import EditHoldNotice from '../components/EditHoldNotice.vue';
import SaveRefusalNotice from '../components/SaveRefusalNotice.vue';
import { useLease } from '../composables/useLease';
import { useSaveConflict } from '../composables/useSaveConflict';
import { useLiveRefresh } from '../composables/useLiveRefresh';

const categoriesStore = useCategoriesStore();

const showAddModal = ref(false);
const showEditModal = ref(false);
const showDeleteConfirm = ref(false);
const categoryToDelete = ref<Category | null>(null);
const editingCategory = ref<Category | null>(null);
const activeTab = ref<'expense' | 'income'>('expense');

const newCategory = ref<CreateCategoryRequest>({
  name: '',
  category_type: 'expense',
  color: '#3b82f6',
  icon: undefined,
  parent_id: undefined,
});

const editForm = ref({
  name: '',
  color: '#3b82f6',
  icon: '',
  parent_id: '',
});

// Preset colors for easy selection
const presetColors = [
  '#ef4444', // red
  '#f97316', // orange
  '#f59e0b', // amber
  '#eab308', // yellow
  '#84cc16', // lime
  '#22c55e', // green
  '#14b8a6', // teal
  '#06b6d4', // cyan
  '#3b82f6', // blue
  '#6366f1', // indigo
  '#8b5cf6', // violet
  '#a855f7', // purple
  '#d946ef', // fuchsia
  '#ec4899', // pink
  '#f43f5e', // rose
  '#6b7280', // gray
];

// Categories of the active tab, sorted (system first, then alphabetical)
const tabCategories = computed(() => {
  return categoriesStore.categories
    .filter(c => c.category_type === activeTab.value && c.is_active)
    .sort((a, b) => {
      if (a.is_system !== b.is_system) return a.is_system ? -1 : 1;
      return a.name.localeCompare(b.name);
    });
});

// Top-level categories (no parent) for the active tab
const topLevelCategories = computed(() => {
  return tabCategories.value.filter(c => !c.parent_id);
});

// Get the subcategories of a given parent
function childrenOf(parentId: string): Category[] {
  return tabCategories.value.filter(c => c.parent_id === parentId);
}

// Categories eligible to be a parent: same type, top-level only (one level
// of nesting), and excluding the category currently being edited.
const availableParents = computed(() => {
  const excludeId = editingCategory.value?.id;
  return tabCategories.value.filter(c => !c.parent_id && c.id !== excludeId);
});

// User-created categories only
const userCategories = computed(() => {
  return categoriesStore.categories.filter(c => !c.is_system && c.is_active);
});

async function handleSubmit() {
  if (!newCategory.value.name.trim()) {
    return;
  }
  try {
    newCategory.value.category_type = activeTab.value;
    await categoriesStore.createCategory(newCategory.value);
    showAddModal.value = false;
    resetForm();
  } catch (e) {
    console.error('Failed to create category:', e);
    alert('Failed to create category. Please try again.');
  }
}

function resetForm() {
  newCategory.value = {
    name: '',
    category_type: activeTab.value,
    color: '#3b82f6',
    icon: undefined,
    parent_id: undefined,
  };
}

/**
 * The version the edit form started from, and what to do if a save is refused
 * because someone else saved first.
 */
const conflict = useSaveConflict<Category>({
  label: 'category',
  versionOf: (c) => c.row_version,
  fetchLatest: async () => {
    const id = editingCategory.value?.id;
    if (!id) return undefined;
    await categoriesStore.fetchCategories();
    return categoriesStore.categoriesById[id];
  },
  loadIntoForm: fillEditForm,
});

/**
 * The edit hold. Taken while the edit dialog is open on a category — never for
 * a new one — and handed back when it closes. On a single computer it is always
 * granted, so nothing here changes for someone using indiBudget alone.
 */
const lease = useLease(
  'category',
  () => (showEditModal.value ? editingCategory.value?.id : null),
  {
    // Refused as the form opened means it was locked before anything was
    // typed, so it may be showing what the other person has since changed.
    onRegained: (_id, refusedAt) => {
      if (refusedAt === 'acquire') void conflict.loadLatest();
    },
  }
);

/** Locked until the hold is confirmed, so nobody types into a form they cannot save. */
const editLocked = computed(() => !lease.held.value);
const savingEdit = ref(false);

function fillEditForm(category: Category) {
  editingCategory.value = category;
  editForm.value = {
    name: category.name,
    color: category.color,
    icon: category.icon || '',
    parent_id: category.parent_id || '',
  };
}

function openEditModal(category: Category) {
  if (category.is_system) {
    alert('System categories cannot be edited.');
    return;
  }
  fillEditForm(category);
  conflict.begin(category);
  showEditModal.value = true;
}

async function handleEditSubmit() {
  if (!editingCategory.value || !editForm.value.name.trim() || editLocked.value) {
    return;
  }
  savingEdit.value = true;
  try {
    const { updateCategory } = await import('../services/api');
    await updateCategory({
      id: editingCategory.value.id,
      name: editForm.value.name,
      color: editForm.value.color,
      icon: editForm.value.icon || undefined,
      // Empty string clears the parent (backend treats "" as None)
      parent_id: editForm.value.parent_id,
    }, conflict.version.value);
    await categoriesStore.fetchCategories();
    showEditModal.value = false;
    editingCategory.value = null;
  } catch (e) {
    // The dialog stays open with everything typed; the refusal says why.
    console.error('Failed to update category:', e);
    conflict.refused(e);
  } finally {
    savingEdit.value = false;
  }
}

function confirmDelete(category: Category) {
  if (category.is_system) {
    alert('System categories cannot be deleted.');
    return;
  }
  categoryToDelete.value = category;
  showDeleteConfirm.value = true;
}

async function handleDeleteCategory() {
  if (!categoryToDelete.value) return;
  try {
    const { deleteCategory } = await import('../services/api');
    await deleteCategory(categoryToDelete.value.id);
    await categoriesStore.fetchCategories();
    showDeleteConfirm.value = false;
    categoryToDelete.value = null;
  } catch (e) {
    console.error('Failed to delete category:', e);
    alert('Failed to delete category. Please try again.');
  }
}

onMounted(() => {
  categoriesStore.fetchCategories();
});
useLiveRefresh(categoriesStore.fetchCategories, {
  busy: () => showAddModal.value || showEditModal.value || showDeleteConfirm.value,
});
</script>

<template>
  <div class="p-6">
    <div class="flex justify-between items-center mb-6">
      <h1 class="text-2xl font-bold text-gray-900 dark:text-white">Categories</h1>
      <button
        @click="showAddModal = true"
        class="px-4 py-2 bg-blue-600 text-white rounded-lg hover:bg-blue-700 transition-colors flex items-center gap-2"
      >
        <svg class="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24">
          <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M12 4v16m8-8H4" />
        </svg>
        Add Category
      </button>
    </div>

    <!-- Summary Card -->
    <div class="bg-linear-to-r from-purple-600 to-indigo-600 rounded-lg shadow-lg p-6 mb-6 text-white">
      <div class="flex flex-col md:flex-row md:items-center md:justify-between">
        <div>
          <h2 class="text-lg opacity-90 mb-1">Category Overview</h2>
          <p class="text-3xl font-bold">{{ categoriesStore.categories.length }} Categories</p>
        </div>
        <div class="flex gap-6 mt-4 md:mt-0">
          <div class="text-center">
            <p class="text-sm opacity-75">Expense</p>
            <p class="text-xl font-semibold">{{ categoriesStore.expenseCategories.length }}</p>
          </div>
          <div class="text-center">
            <p class="text-sm opacity-75">Income</p>
            <p class="text-xl font-semibold">{{ categoriesStore.incomeCategories.length }}</p>
          </div>
          <div class="text-center">
            <p class="text-sm opacity-75">Custom</p>
            <p class="text-xl font-semibold">{{ userCategories.length }}</p>
          </div>
        </div>
      </div>
    </div>

    <!-- Tab Selector -->
    <div class="flex gap-2 mb-6">
      <button
        @click="activeTab = 'expense'"
        :class="[
          'px-4 py-2 rounded-lg font-medium transition-colors',
          activeTab === 'expense'
            ? 'bg-red-600 text-white'
            : 'bg-gray-100 dark:bg-gray-700 text-gray-700 dark:text-gray-300 hover:bg-gray-200 dark:hover:bg-gray-600'
        ]"
      >
        Expense Categories
      </button>
      <button
        @click="activeTab = 'income'"
        :class="[
          'px-4 py-2 rounded-lg font-medium transition-colors',
          activeTab === 'income'
            ? 'bg-green-600 text-white'
            : 'bg-gray-100 dark:bg-gray-700 text-gray-700 dark:text-gray-300 hover:bg-gray-200 dark:hover:bg-gray-600'
        ]"
      >
        Income Categories
      </button>
    </div>

    <!-- Categories Grid (top-level cards with nested subcategories) -->
    <div v-if="tabCategories.length > 0" class="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-4">
      <div
        v-for="category in topLevelCategories"
        :key="category.id"
        class="bg-white dark:bg-gray-800 rounded-lg shadow-sm p-4 hover:shadow-md transition-shadow"
      >
        <div class="flex items-start justify-between">
          <div class="flex items-center gap-3">
            <div
              class="w-10 h-10 rounded-full flex items-center justify-center"
              :style="{ backgroundColor: category.color + '20' }"
            >
              <div class="w-4 h-4 rounded-full" :style="{ backgroundColor: category.color }"></div>
            </div>
            <div>
              <h3 class="font-semibold text-gray-900 dark:text-white">{{ category.name }}</h3>
              <div class="flex items-center gap-2 mt-1">
                <span
                  v-if="category.is_system"
                  class="px-1.5 py-0.5 text-xs font-medium bg-gray-100 dark:bg-gray-700 text-gray-500 dark:text-gray-400 rounded-sm"
                >
                  System
                </span>
                <span
                  v-else
                  class="px-1.5 py-0.5 text-xs font-medium bg-purple-100 dark:bg-purple-900/30 text-purple-600 dark:text-purple-400 rounded-sm"
                >
                  Custom
                </span>
                <span
                  v-if="childrenOf(category.id).length > 0"
                  class="px-1.5 py-0.5 text-xs font-medium bg-blue-100 dark:bg-blue-900/30 text-blue-600 dark:text-blue-400 rounded-sm"
                >
                  {{ childrenOf(category.id).length }} sub
                </span>
              </div>
            </div>
          </div>
          <div v-if="!category.is_system" class="flex gap-1">
            <button
              @click="openEditModal(category)"
              class="p-1.5 text-gray-400 hover:text-blue-600 transition-colors"
              title="Edit category"
            >
              <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M11 5H6a2 2 0 00-2 2v11a2 2 0 002 2h11a2 2 0 002-2v-5m-1.414-9.414a2 2 0 112.828 2.828L11.828 15H9v-2.828l8.586-8.586z" />
              </svg>
            </button>
            <button
              @click="confirmDelete(category)"
              class="p-1.5 text-gray-400 hover:text-red-600 transition-colors"
              title="Delete category"
            >
              <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M19 7l-.867 12.142A2 2 0 0116.138 21H7.862a2 2 0 01-1.995-1.858L5 7m5 4v6m4-6v6m1-10V4a1 1 0 00-1-1h-4a1 1 0 00-1 1v3M4 7h16" />
              </svg>
            </button>
          </div>
        </div>

        <!-- Subcategories -->
        <div
          v-if="childrenOf(category.id).length > 0"
          class="mt-3 pl-3 border-l-2 border-gray-100 dark:border-gray-700 space-y-2"
        >
          <div
            v-for="child in childrenOf(category.id)"
            :key="child.id"
            class="flex items-center justify-between group"
          >
            <div class="flex items-center gap-2">
              <div class="w-3 h-3 rounded-full" :style="{ backgroundColor: child.color }"></div>
              <span class="text-sm text-gray-700 dark:text-gray-300">{{ child.name }}</span>
              <span
                v-if="!child.is_system"
                class="px-1.5 py-0.5 text-[10px] font-medium bg-purple-100 dark:bg-purple-900/30 text-purple-600 dark:text-purple-400 rounded-sm"
              >
                Custom
              </span>
            </div>
            <div v-if="!child.is_system" class="flex gap-1 opacity-0 group-hover:opacity-100 transition-opacity">
              <button
                @click="openEditModal(child)"
                class="p-1 text-gray-400 hover:text-blue-600 transition-colors"
                title="Edit category"
              >
                <svg class="w-3.5 h-3.5" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                  <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M11 5H6a2 2 0 00-2 2v11a2 2 0 002 2h11a2 2 0 002-2v-5m-1.414-9.414a2 2 0 112.828 2.828L11.828 15H9v-2.828l8.586-8.586z" />
                </svg>
              </button>
              <button
                @click="confirmDelete(child)"
                class="p-1 text-gray-400 hover:text-red-600 transition-colors"
                title="Delete category"
              >
                <svg class="w-3.5 h-3.5" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                  <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M19 7l-.867 12.142A2 2 0 0116.138 21H7.862a2 2 0 01-1.995-1.858L5 7m5 4v6m4-6v6m1-10V4a1 1 0 00-1-1h-4a1 1 0 00-1 1v3M4 7h16" />
                </svg>
              </button>
            </div>
          </div>
        </div>
      </div>
    </div>

    <!-- Empty State -->
    <div v-else class="bg-white dark:bg-gray-800 rounded-lg shadow-sm p-12 text-center">
      <svg class="w-16 h-16 mx-auto text-gray-400" fill="none" stroke="currentColor" viewBox="0 0 24 24">
        <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M7 7h.01M7 3h5c.512 0 1.024.195 1.414.586l7 7a2 2 0 010 2.828l-7 7a2 2 0 01-2.828 0l-7-7A1.994 1.994 0 013 12V7a4 4 0 014-4z" />
      </svg>
      <h3 class="text-lg font-medium text-gray-900 dark:text-white mt-4">No {{ activeTab }} categories</h3>
      <p class="text-gray-500 dark:text-gray-400 mt-2 mb-4">Create your first custom {{ activeTab }} category.</p>
      <button
        @click="showAddModal = true"
        class="px-4 py-2 bg-blue-600 text-white rounded-lg hover:bg-blue-700 transition-colors"
      >
        Add Category
      </button>
    </div>

    <!-- Add Category Modal -->
    <div
      v-if="showAddModal"
      class="fixed inset-0 bg-black bg-opacity-50 flex items-center justify-center z-50"
      @click.self="showAddModal = false"
    >
      <div class="bg-white dark:bg-gray-800 rounded-lg shadow-xl max-w-md w-full mx-4">
        <div class="p-4 border-b border-gray-200 dark:border-gray-700 flex items-center gap-3">
          <div class="p-2 bg-purple-100 dark:bg-purple-900 rounded-lg">
            <svg class="w-5 h-5 text-purple-600 dark:text-purple-400" fill="none" stroke="currentColor" viewBox="0 0 24 24">
              <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M7 7h.01M7 3h5c.512 0 1.024.195 1.414.586l7 7a2 2 0 010 2.828l-7 7a2 2 0 01-2.828 0l-7-7A1.994 1.994 0 013 12V7a4 4 0 014-4z" />
            </svg>
          </div>
          <h3 class="text-lg font-semibold text-gray-900 dark:text-white">Add {{ activeTab === 'expense' ? 'Expense' : 'Income' }} Category</h3>
        </div>
        <form @submit.prevent="handleSubmit" class="p-4 space-y-4">
          <div>
            <label class="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">
              Category Name <span class="text-red-500">*</span>
            </label>
            <input
              v-model="newCategory.name"
              type="text"
              required
              placeholder="e.g., Subscriptions"
              class="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white focus:ring-2 focus:ring-purple-500 focus:border-transparent"
            />
          </div>
          <div>
            <label class="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">
              Parent Category <span class="text-gray-400 font-normal">(optional)</span>
            </label>
            <select
              v-model="newCategory.parent_id"
              class="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white focus:ring-2 focus:ring-purple-500 focus:border-transparent"
            >
              <option :value="undefined">None (top-level category)</option>
              <option v-for="parent in availableParents" :key="parent.id" :value="parent.id">
                {{ parent.name }}
              </option>
            </select>
            <p class="text-xs text-gray-500 dark:text-gray-400 mt-1">
              Make this a subcategory of an existing {{ activeTab }} category.
            </p>
          </div>
          <div>
            <label class="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-2">Color</label>
            <div class="grid grid-cols-8 gap-2">
              <button
                v-for="color in presetColors"
                :key="color"
                type="button"
                @click="newCategory.color = color"
                :class="[
                  'w-8 h-8 rounded-full border-2 transition-all',
                  newCategory.color === color
                    ? 'border-gray-900 dark:border-white scale-110'
                    : 'border-transparent hover:scale-105'
                ]"
                :style="{ backgroundColor: color }"
              ></button>
            </div>
            <div class="mt-3 flex items-center gap-2">
              <label class="text-sm text-gray-500">Custom:</label>
              <input
                v-model="newCategory.color"
                type="color"
                class="w-8 h-8 rounded-sm cursor-pointer"
              />
              <span class="text-sm text-gray-500">{{ newCategory.color }}</span>
            </div>
          </div>
          <div class="flex justify-end gap-3 pt-4">
            <button
              type="button"
              @click="showAddModal = false"
              class="px-4 py-2 text-gray-700 dark:text-gray-300 hover:bg-gray-100 dark:hover:bg-gray-700 rounded-lg transition-colors"
            >
              Cancel
            </button>
            <button
              type="submit"
              class="px-4 py-2 bg-purple-600 text-white rounded-lg hover:bg-purple-700 transition-colors"
            >
              Add Category
            </button>
          </div>
        </form>
      </div>
    </div>

    <!-- Edit Category Modal -->
    <div
      v-if="showEditModal && editingCategory"
      class="fixed inset-0 bg-black bg-opacity-50 flex items-center justify-center z-50"
      @click.self="showEditModal = false"
    >
      <div class="bg-white dark:bg-gray-800 rounded-lg shadow-xl max-w-md w-full mx-4">
        <div class="p-4 border-b border-gray-200 dark:border-gray-700 flex items-center gap-3">
          <div class="p-2 bg-blue-100 dark:bg-blue-900 rounded-lg">
            <svg class="w-5 h-5 text-blue-600 dark:text-blue-400" fill="none" stroke="currentColor" viewBox="0 0 24 24">
              <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M11 5H6a2 2 0 00-2 2v11a2 2 0 002 2h11a2 2 0 002-2v-5m-1.414-9.414a2 2 0 112.828 2.828L11.828 15H9v-2.828l8.586-8.586z" />
            </svg>
          </div>
          <h3 class="text-lg font-semibold text-gray-900 dark:text-white">Edit Category</h3>
        </div>
        <form @submit.prevent="handleEditSubmit" class="p-4 space-y-4">
          <EditHoldNotice
            :message="lease.message.value"
            :held-by="lease.heldBy.value"
            :pending="lease.pending.value"
            @retry="lease.retry()"
          />
          <SaveRefusalNotice
            :sentence="conflict.sentence.value"
            :kind="conflict.kind.value"
            :note="conflict.note.value"
            :reloading="conflict.reloading.value"
            @load-latest="conflict.loadLatest()"
            @keep-mine="conflict.keepMine()"
          />
          <fieldset :disabled="editLocked" :class="['space-y-4 min-w-0', { 'opacity-60': editLocked }]">
          <div>
            <label class="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">
              Category Name <span class="text-red-500">*</span>
            </label>
            <input
              v-model="editForm.name"
              type="text"
              required
              class="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white focus:ring-2 focus:ring-blue-500 focus:border-transparent"
            />
          </div>
          <div>
            <label class="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">
              Parent Category <span class="text-gray-400 font-normal">(optional)</span>
            </label>
            <select
              v-model="editForm.parent_id"
              class="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white focus:ring-2 focus:ring-blue-500 focus:border-transparent"
            >
              <option value="">None (top-level category)</option>
              <option v-for="parent in availableParents" :key="parent.id" :value="parent.id">
                {{ parent.name }}
              </option>
            </select>
          </div>
          <div>
            <label class="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-2">Color</label>
            <div class="grid grid-cols-8 gap-2">
              <button
                v-for="color in presetColors"
                :key="color"
                type="button"
                @click="editForm.color = color"
                :class="[
                  'w-8 h-8 rounded-full border-2 transition-all',
                  editForm.color === color
                    ? 'border-gray-900 dark:border-white scale-110'
                    : 'border-transparent hover:scale-105'
                ]"
                :style="{ backgroundColor: color }"
              ></button>
            </div>
            <div class="mt-3 flex items-center gap-2">
              <label class="text-sm text-gray-500">Custom:</label>
              <input
                v-model="editForm.color"
                type="color"
                class="w-8 h-8 rounded-sm cursor-pointer"
              />
              <span class="text-sm text-gray-500">{{ editForm.color }}</span>
            </div>
          </div>
          </fieldset>
          <div class="flex justify-end gap-3 pt-4">
            <button
              type="button"
              @click="showEditModal = false"
              class="px-4 py-2 text-gray-700 dark:text-gray-300 hover:bg-gray-100 dark:hover:bg-gray-700 rounded-lg transition-colors"
            >
              Cancel
            </button>
            <button
              type="submit"
              :disabled="editLocked || savingEdit"
              class="px-4 py-2 bg-blue-600 text-white rounded-lg hover:bg-blue-700 transition-colors disabled:opacity-50 disabled:cursor-not-allowed"
            >
              Save Changes
            </button>
          </div>
        </form>
      </div>
    </div>

    <!-- Delete Confirmation -->
    <ConfirmDialog
      :show="showDeleteConfirm"
      title="Delete Category"
      :message="`Are you sure you want to delete '${categoryToDelete?.name}'? Transactions using this category will become uncategorized.`"
      confirm-text="Delete"
      cancel-text="Cancel"
      variant="danger"
      @confirm="handleDeleteCategory"
      @cancel="showDeleteConfirm = false"
      @update:show="showDeleteConfirm = $event"
    />
  </div>
</template>
