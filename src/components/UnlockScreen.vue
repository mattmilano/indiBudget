<script setup lang="ts">
/**
 * Shown instead of the app while an encrypted budget is locked.
 *
 * Mounted on its own by `main.ts`: nothing else of the app — no store, no
 * screen — exists until the budget has been opened.
 */
import { onMounted, ref } from 'vue';
import { invokeLocal } from '../lib/rpc';
import * as api from '../services/api';
import { useUnlock } from '../composables/useUnlock';

defineProps<{
  /** Encryption was turned on before indiBudget really encrypted the file. */
  needsUpgrade?: boolean;
}>();

const { password, phase, error, notice, submit, carryOn } = useUnlock({
  unlock: api.unlockEncryption,
  reload: () => window.location.reload(),
});

const showForgotten = ref(false);

/** Where the budget is, for someone who has to start again without it. */
const databasePath = ref<string | null>(null);
onMounted(async () => {
  try {
    databasePath.value = await invokeLocal<string>('get_database_path');
  } catch {
    // The explanation still stands without the exact place.
  }
});
</script>

<template>
  <div class="min-h-screen flex items-center justify-center p-6 bg-gray-100 dark:bg-gray-900">
    <div class="w-full max-w-md bg-white dark:bg-gray-800 rounded-xl shadow-lg p-8 space-y-5">
      <div class="flex items-center gap-3">
        <div class="w-10 h-10 bg-blue-600 rounded-lg flex items-center justify-center shrink-0">
          <svg class="w-6 h-6 text-white" fill="none" stroke="currentColor" viewBox="0 0 24 24" aria-hidden="true">
            <path
              stroke-linecap="round"
              stroke-linejoin="round"
              stroke-width="2"
              d="M12 15v2m-6 4h12a2 2 0 002-2v-6a2 2 0 00-2-2H6a2 2 0 00-2 2v6a2 2 0 002 2zm10-10V7a4 4 0 00-8 0v4h8z"
            />
          </svg>
        </div>
        <div>
          <h1 class="text-xl font-semibold text-gray-900 dark:text-white">indiBudget is locked</h1>
          <p class="text-sm text-gray-500 dark:text-gray-400">Your budget is encrypted. Enter your password to open it.</p>
        </div>
      </div>

      <template v-if="phase === 'notice'">
        <p
          role="status"
          data-test="notice"
          class="px-4 py-3 rounded-lg bg-blue-50 dark:bg-blue-900/30 text-blue-900 dark:text-blue-200 text-sm leading-relaxed"
        >
          {{ notice }}
        </p>
        <button
          class="w-full px-4 py-2 bg-blue-600 text-white rounded-lg hover:bg-blue-700 transition-colors"
          @click="carryOn"
        >
          Continue
        </button>
      </template>

      <form v-else class="space-y-4" @submit.prevent="submit">
        <p
          v-if="needsUpgrade"
          data-test="upgrade"
          class="px-4 py-3 rounded-lg bg-amber-50 dark:bg-amber-900/30 text-amber-900 dark:text-amber-200 text-sm leading-relaxed"
        >
          Earlier versions of indiBudget asked for this password but did not actually encrypt your budget file.
          When you unlock it, indiBudget will encrypt it now. This may take a moment for a large budget.
        </p>

        <div>
          <label for="unlock-password" class="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">
            Password
          </label>
          <input
            id="unlock-password"
            v-model="password"
            type="password"
            autocomplete="current-password"
            autofocus
            :disabled="phase === 'working'"
            class="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white"
          />
        </div>

        <p
          v-if="error"
          role="alert"
          data-test="error"
          class="px-4 py-2 rounded-lg bg-red-50 dark:bg-red-900/20 text-red-700 dark:text-red-400 text-sm"
        >
          {{ error }}
        </p>

        <button
          type="submit"
          :disabled="phase === 'working'"
          class="w-full px-4 py-2 bg-blue-600 text-white rounded-lg hover:bg-blue-700 transition-colors disabled:opacity-50"
        >
          {{ phase === 'working' ? (needsUpgrade ? 'Unlocking and encrypting…' : 'Unlocking…') : 'Unlock' }}
        </button>
      </form>

      <div class="pt-2 border-t border-gray-200 dark:border-gray-700">
        <button
          type="button"
          class="text-sm text-blue-600 dark:text-blue-400 hover:underline"
          :aria-expanded="showForgotten"
          @click="showForgotten = !showForgotten"
        >
          Forgotten your password?
        </button>
        <div
          v-if="showForgotten"
          data-test="forgotten"
          class="mt-2 space-y-2 text-sm text-gray-600 dark:text-gray-400 leading-relaxed"
        >
          <p>
            There is no way to recover your budget without it. indiBudget never stores your password, and nobody —
            including the people who make indiBudget — can open the budget without it.
          </p>
          <p>
            If you have a backup file you exported earlier, you can start again from that: close indiBudget, move
            the budget file<template v-if="databasePath"> (<code class="break-all">{{ databasePath }}</code>)</template>
            and <code>encryption.json</code> beside it into another folder — keep them, in case the password comes
            back to you — then open indiBudget, which starts a new, empty budget, and restore the backup from
            Settings.
          </p>
        </div>
      </div>
    </div>
  </div>
</template>
