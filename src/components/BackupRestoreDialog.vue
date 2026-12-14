<script setup lang="ts">
// Restoring a backup, one step at a time.
//
// The file is read first to see whether it is password-protected. Then the
// whole restore is run as a preview, which the backend undoes, so the person
// confirms knowing exactly what will happen: whether this is an exact copy
// into an empty budget or a merge into one with data, how many records will
// be added, and any refusal, before anything is changed.
import { computed, ref, watch } from 'vue';
import * as api from '../services/api';
import type { BackupFileInfo, RestoreReport } from '../types';
import { NEVER_RESTORED, restoreModeExplanation, restoreTotals } from '../utils/backup';

const props = defineProps<{
  /** The chosen file; the dialog is open while this is set. */
  path: string | null;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'restored', report: RestoreReport): void;
}>();

type Step = 'reading' | 'password' | 'checking' | 'confirm' | 'restoring' | 'refused';

const step = ref<Step>('reading');
const info = ref<BackupFileInfo | null>(null);
const password = ref('');
const passwordError = ref('');
const preview = ref<RestoreReport | null>(null);
const refusal = ref('');

function sentenceOf(e: unknown): string {
  if (e instanceof Error) return e.message;
  if (typeof e === 'string') return e;
  return 'Something went wrong reading the backup. Please try again.';
}

function reset() {
  step.value = 'reading';
  info.value = null;
  password.value = '';
  passwordError.value = '';
  preview.value = null;
  refusal.value = '';
}

async function begin(path: string) {
  reset();
  try {
    info.value = await api.getBackupInfo(path);
  } catch (e) {
    refusal.value = sentenceOf(e);
    step.value = 'refused';
    return;
  }
  if (info.value.encrypted) {
    step.value = 'password';
  } else {
    await check();
  }
}

/** Run the restore as a preview; nothing is changed. */
async function check() {
  if (!props.path) return;
  const usingPassword = info.value?.encrypted ?? false;
  step.value = 'checking';
  passwordError.value = '';
  try {
    preview.value = await api.previewBackupImport(
      props.path,
      usingPassword ? password.value : undefined,
    );
    step.value = 'confirm';
  } catch (e) {
    // A wrong password is worth another try; anything else stops here.
    if (usingPassword && /password/i.test(sentenceOf(e))) {
      passwordError.value = sentenceOf(e);
      step.value = 'password';
    } else {
      refusal.value = sentenceOf(e);
      step.value = 'refused';
    }
  }
}

async function restore() {
  if (!props.path) return;
  step.value = 'restoring';
  try {
    const report = await api.importBackup(
      props.path,
      info.value?.encrypted ? password.value : undefined,
    );
    password.value = '';
    emit('restored', report);
  } catch (e) {
    refusal.value = sentenceOf(e);
    step.value = 'refused';
  }
}

function close() {
  password.value = '';
  emit('close');
}

watch(
  () => props.path,
  (path) => {
    if (path) begin(path);
  },
  { immediate: true },
);

const createdAt = computed(() => {
  const raw = preview.value?.backup.created_at ?? info.value?.created_at;
  return raw ? new Date(raw).toLocaleString() : 'an unknown date';
});

const totals = computed(() => (preview.value ? restoreTotals(preview.value) : null));
const shownKinds = computed(() => preview.value?.kinds.filter((k) => k.in_backup > 0) ?? []);
const busy = computed(() => ['reading', 'checking', 'restoring'].includes(step.value));

const inputClass =
  'w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white';
</script>

<template>
  <div
    v-if="path"
    class="fixed inset-0 bg-black/50 flex items-center justify-center z-50 p-4"
    @click.self="!busy && close()"
  >
    <div
      class="bg-white dark:bg-gray-800 rounded-lg shadow-xl max-w-lg w-full max-h-[90vh] flex flex-col"
      role="dialog"
      aria-labelledby="restore-title"
    >
      <div class="p-4 border-b border-gray-200 dark:border-gray-700">
        <h2 id="restore-title" class="text-lg font-semibold text-gray-900 dark:text-white">Restore a backup</h2>
        <p class="text-sm text-gray-500 dark:text-gray-400 mt-1">Made {{ createdAt }}</p>
      </div>

      <div class="p-4 space-y-4 overflow-y-auto text-sm text-gray-700 dark:text-gray-300">
        <div v-if="busy" class="flex items-center gap-3">
          <div class="animate-spin rounded-full h-5 w-5 border-b-2 border-blue-600"></div>
          <span>{{ step === 'restoring' ? 'Restoring…' : 'Checking the backup…' }}</span>
        </div>

        <!-- Password -->
        <form v-else-if="step === 'password'" class="space-y-3" @submit.prevent="check">
          <p>This backup is protected with a password. Enter the password it was exported with.</p>
          <input
            v-model="password"
            type="password"
            autocomplete="off"
            :class="inputClass"
            aria-label="Backup password"
            autofocus
          />
          <p v-if="passwordError" class="text-red-700 dark:text-red-400">{{ passwordError }}</p>
        </form>

        <!-- Confirm -->
        <template v-else-if="step === 'confirm' && preview">
          <p
            :class="[
              'px-3 py-2 rounded-lg',
              preview.mode === 'empty'
                ? 'bg-blue-50 dark:bg-blue-900/20 text-blue-800 dark:text-blue-200'
                : 'bg-yellow-50 dark:bg-yellow-900/20 text-yellow-800 dark:text-yellow-200',
            ]"
          >
            <span class="font-medium">{{ preview.mode === 'empty' ? 'Exact copy.' : 'Merge.' }}</span>
            {{ restoreModeExplanation(preview.mode) }}
          </p>

          <table class="w-full text-left">
            <thead class="text-xs text-gray-500 dark:text-gray-400">
              <tr>
                <th class="py-1 font-medium">In the backup</th>
                <th class="py-1 font-medium text-right">Will be added</th>
                <th class="py-1 font-medium text-right">Already here</th>
                <th v-if="totals && totals.keptExisting > 0" class="py-1 font-medium text-right">Yours kept</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="k in shownKinds" :key="k.kind" class="border-t border-gray-100 dark:border-gray-700">
                <td class="py-1">{{ k.label }} ({{ k.in_backup }})</td>
                <td class="py-1 text-right">{{ k.added + k.replaced }}</td>
                <td class="py-1 text-right">{{ k.already_present }}</td>
                <td v-if="totals && totals.keptExisting > 0" class="py-1 text-right">{{ k.kept_existing }}</td>
              </tr>
            </tbody>
          </table>

          <p v-if="totals && totals.added === 0">
            Nothing to add: everything in this backup is already in this budget.
          </p>
          <p v-if="totals && totals.keptExisting > 0" class="text-xs text-gray-500 dark:text-gray-400">
            “Yours kept” are records that have changed since the backup was made. This budget’s newer copy stays as it is.
          </p>
          <p v-if="!info?.encrypted" class="text-xs text-gray-500 dark:text-gray-400">
            This backup file is not password-protected; anyone who has it can read it.
          </p>
          <p class="text-xs text-gray-500 dark:text-gray-400">{{ NEVER_RESTORED }}</p>
          <p class="text-xs text-gray-500 dark:text-gray-400">
            The restore is all or nothing: if anything goes wrong, nothing is changed.
          </p>
        </template>

        <!-- Refused -->
        <p v-else-if="step === 'refused'" class="text-red-700 dark:text-red-400">{{ refusal }}</p>
      </div>

      <div class="px-4 py-3 bg-gray-50 dark:bg-gray-700/50 flex justify-end gap-3 rounded-b-lg">
        <button
          type="button"
          :disabled="step === 'restoring'"
          class="px-4 py-2 text-sm font-medium text-gray-700 dark:text-gray-300 bg-white dark:bg-gray-700 border border-gray-300 dark:border-gray-600 rounded-lg hover:bg-gray-50 dark:hover:bg-gray-600 disabled:opacity-50"
          @click="close"
        >
          {{ step === 'refused' ? 'Close' : 'Cancel' }}
        </button>
        <button
          v-if="step === 'password'"
          type="button"
          :disabled="password.length === 0"
          class="px-4 py-2 text-sm font-medium text-white bg-blue-600 hover:bg-blue-700 rounded-lg disabled:opacity-50"
          @click="check"
        >
          Continue
        </button>
        <button
          v-if="step === 'confirm' && preview"
          type="button"
          :disabled="!!totals && totals.added === 0"
          class="px-4 py-2 text-sm font-medium text-white bg-blue-600 hover:bg-blue-700 rounded-lg disabled:opacity-50"
          @click="restore"
        >
          {{ preview.mode === 'empty' ? 'Restore exact copy' : 'Add missing records' }}
        </button>
      </div>
    </div>
  </div>
</template>
