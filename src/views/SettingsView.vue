<script setup lang="ts">
import { askToConfirm } from '../utils/confirm';
import { ref, computed, onMounted, watch, nextTick } from 'vue';
import { save, open } from '@tauri-apps/plugin-dialog';
import * as api from '../services/api';
import * as simplefin from '../services/simplefin';
import { useTheme, type ThemeMode } from '../composables/useTheme';
import { useAccountsStore } from '../stores';
import { useMultiUserStore } from '../stores/multiuser';
import BackupRestoreDialog from '../components/BackupRestoreDialog.vue';
import {
  PLAINTEXT_WARNING,
  PASSWORD_WARNING,
  NEVER_RESTORED,
  MIN_BACKUP_PASSWORD_LENGTH,
  describeRestoreResult,
} from '../utils/backup';
import type {
  EncryptionStatus,
  BackupMetadata,
  RestoreReport,
  SimpleFINStatus,
  SimpleFINSyncReport,
  SimpleFINReviewItem,
} from '../types';

const { currentTheme, setTheme } = useTheme();
const accountsStore = useAccountsStore();
const sharing = useMultiUserStore();

const settings = ref({
  currency: 'USD',
  dateFormat: 'MM/DD/YYYY',
  theme: currentTheme.value as string,
  notifications: {
    upcomingBills: true,
    budgetAlerts: true,
    goalProgress: true,
    reminderDays: 3,
    showAmount: true,
  },
  backup: {
    reminderEnabled: true,
    reminderDays: 7,
  },
});

// Backup reminder state
const lastBackupDate = ref<string | null>(null);
const backupOverdue = ref(false);
const daysSinceBackup = ref(0);

// Watch for theme changes and apply them
watch(() => settings.value.theme, (newTheme) => {
  setTheme(newTheme as ThemeMode);
});

const notificationStatus = ref('');
const isCheckingNotifications = ref(false);

// Encryption state
const encryptionStatus = ref<EncryptionStatus>({ enabled: false, unlocked: false, needs_upgrade: false });
const encryptionPassword = ref('');
const encryptionConfirmPassword = ref('');
const encryptionOldPassword = ref('');
const encryptionNewPassword = ref('');
const encryptionMessage = ref('');
const encryptionError = ref('');
const showChangePassword = ref(false);
const isEncryptionLoading = ref(false);

// Backup state
const backupMessage = ref('');
const backupError = ref('');
const isBackupLoading = ref(false);
const lastBackupInfo = ref<BackupMetadata | null>(null);
// Export protection. Off by default only because a forgotten password makes
// the backup useless; the plain-text warning is shown whenever it is off.
const protectBackup = ref(false);
const backupPassword = ref('');
const backupPasswordConfirm = ref('');
// The file being restored; the restore dialog is open while it is set.
const restorePath = ref<string | null>(null);

function checkBackupStatus() {
  const lastBackup = localStorage.getItem('indibudget-last-backup');
  lastBackupDate.value = lastBackup;

  if (lastBackup && settings.value.backup.reminderEnabled) {
    const lastDate = new Date(lastBackup);
    const now = new Date();
    const diffTime = now.getTime() - lastDate.getTime();
    const diffDays = Math.floor(diffTime / (1000 * 60 * 60 * 24));
    daysSinceBackup.value = diffDays;
    backupOverdue.value = diffDays >= settings.value.backup.reminderDays;
  } else if (!lastBackup) {
    daysSinceBackup.value = -1; // Never backed up
    backupOverdue.value = settings.value.backup.reminderEnabled;
  } else {
    backupOverdue.value = false;
  }
}

function recordBackup() {
  const now = new Date().toISOString();
  localStorage.setItem('indibudget-last-backup', now);
  checkBackupStatus();
}

function formatLastBackupDate() {
  if (!lastBackupDate.value) return 'Never';
  const date = new Date(lastBackupDate.value);
  return date.toLocaleDateString('en-US', {
    year: 'numeric',
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

onMounted(async () => {
  // Load saved settings from localStorage
  const saved = localStorage.getItem('indibudget-settings');
  if (saved) {
    try {
      const parsed = JSON.parse(saved);
      settings.value = { ...settings.value, ...parsed };
    } catch (e) {
      console.error('Failed to load settings:', e);
    }
  }

  // Sync theme from the composable (it handles its own storage)
  settings.value.theme = currentTheme.value;

  // Check backup status
  checkBackupStatus();

  // Load encryption status
  try {
    encryptionStatus.value = await api.getEncryptionStatus();
  } catch (e) {
    console.error('Failed to get encryption status:', e);
  }

  // Load accounts for SimpleFIN mapping
  await accountsStore.fetchAccounts();

  await loadSimplefin();
});

const currencies = [
  { value: 'USD', label: 'US Dollar ($)' },
  { value: 'EUR', label: 'Euro (€)' },
  { value: 'GBP', label: 'British Pound (£)' },
  { value: 'CAD', label: 'Canadian Dollar (C$)' },
  { value: 'AUD', label: 'Australian Dollar (A$)' },
  { value: 'JPY', label: 'Japanese Yen (¥)' },
];

const dateFormats = [
  { value: 'MM/DD/YYYY', label: 'MM/DD/YYYY' },
  { value: 'DD/MM/YYYY', label: 'DD/MM/YYYY' },
  { value: 'YYYY-MM-DD', label: 'YYYY-MM-DD' },
];

const themes = [
  { value: 'light', label: 'Light' },
  { value: 'dark', label: 'Dark' },
  { value: 'system', label: 'System' },
];

function saveSettings() {
  localStorage.setItem('indibudget-settings', JSON.stringify(settings.value));
  notificationStatus.value = 'Settings saved successfully!';
  setTimeout(() => { notificationStatus.value = ''; }, 3000);
}

async function testNotification() {
  try {
    await api.sendBillNotification(
      'Test Notification',
      'This is a test notification from indiBudget. Your notifications are working!'
    );
    notificationStatus.value = 'Test notification sent!';
    setTimeout(() => { notificationStatus.value = ''; }, 3000);
  } catch (e) {
    console.error('Failed to send test notification:', e);
    notificationStatus.value = 'Failed to send notification. Check permissions.';
  }
}

async function checkNotificationsNow() {
  if (!settings.value.notifications.upcomingBills) {
    notificationStatus.value = 'Bill notifications are disabled.';
    setTimeout(() => { notificationStatus.value = ''; }, 3000);
    return;
  }

  isCheckingNotifications.value = true;
  try {
    const sent = await api.checkAndSendNotifications(
      settings.value.notifications.reminderDays,
      settings.value.notifications.showAmount
    );
    if (sent > 0) {
      notificationStatus.value = `Sent ${sent} bill reminder(s)!`;
    } else {
      notificationStatus.value = 'No upcoming bills within reminder period.';
    }
    setTimeout(() => { notificationStatus.value = ''; }, 3000);
  } catch (e) {
    console.error('Failed to check notifications:', e);
    notificationStatus.value = 'Failed to check notifications.';
  } finally {
    isCheckingNotifications.value = false;
  }
}

function backupErrorSentence(e: unknown, fallback: string): string {
  if (typeof e === 'string' && e.length > 0) return e;
  if (e instanceof Error && e.message) return e.message;
  return fallback;
}

async function exportData() {
  backupMessage.value = '';
  backupError.value = '';

  if (protectBackup.value) {
    if (backupPassword.value.length < MIN_BACKUP_PASSWORD_LENGTH) {
      backupError.value = `A backup password needs at least ${MIN_BACKUP_PASSWORD_LENGTH} characters.`;
      return;
    }
    if (backupPassword.value !== backupPasswordConfirm.value) {
      backupError.value = 'The two passwords do not match. Type the same password in both boxes.';
      return;
    }
  }

  try {
    const defaultPath = await api.getDefaultBackupPath();
    const path = await save({
      defaultPath,
      filters: [{ name: 'indiBudget backup', extensions: ['json'] }],
      title: protectBackup.value ? 'Export password-protected backup' : 'Export unprotected backup',
    });

    if (!path) return;

    isBackupLoading.value = true;
    const metadata = await api.exportBackup(path, protectBackup.value ? backupPassword.value : undefined);
    lastBackupInfo.value = metadata;
    recordBackup(); // Track the backup date
    backupMessage.value =
      `Backup exported: ${metadata.account_count} accounts, ${metadata.transaction_count} transactions, ` +
      `${metadata.category_count} categories, ${metadata.budget_count} budgets and ${metadata.goal_count} goals. ` +
      (protectBackup.value
        ? 'It is protected with your password.'
        : 'It is not password-protected, so keep it somewhere private.');
    backupPassword.value = '';
    backupPasswordConfirm.value = '';
    setTimeout(() => { backupMessage.value = ''; }, 8000);
  } catch (e) {
    console.error('Failed to export backup:', e);
    backupError.value = backupErrorSentence(e, 'The backup could not be exported. Please try again.');
  } finally {
    isBackupLoading.value = false;
  }
}

async function importData() {
  backupMessage.value = '';
  backupError.value = '';

  try {
    const path = await open({
      multiple: false,
      filters: [{ name: 'indiBudget backup', extensions: ['json'] }],
      title: 'Restore a backup',
    });

    if (!path || typeof path !== 'string') return;
    // The dialog reads the file, asks for a password if it has one, and
    // shows what will happen before anything changes.
    restorePath.value = path;
  } catch (e) {
    console.error('Failed to choose a backup:', e);
    backupError.value = backupErrorSentence(e, 'The backup could not be opened. Please try again.');
  }
}

async function onRestored(report: RestoreReport) {
  restorePath.value = null;
  backupMessage.value = describeRestoreResult(report);
  // Accounts are on screen across the app; refresh them so new balances show.
  await accountsStore.fetchAccounts();
}

// Encryption functions
function clearEncryptionMessages() {
  encryptionMessage.value = '';
  encryptionError.value = '';
}

/** The backend refuses in whole sentences; show them as they are. */
function encryptionSentence(e: unknown, fallback: string): string {
  if (typeof e === 'string' && e.trim()) return e;
  if (e instanceof Error && e.message) return e.message;
  return fallback;
}

async function enableEncryption() {
  clearEncryptionMessages();

  if (encryptionPassword.value.length < 8) {
    encryptionError.value = 'The password must be at least 8 characters long.';
    return;
  }

  if (encryptionPassword.value !== encryptionConfirmPassword.value) {
    encryptionError.value = 'The two passwords do not match.';
    return;
  }

  isEncryptionLoading.value = true;
  try {
    await api.enableEncryption(encryptionPassword.value);
    encryptionStatus.value = await api.getEncryptionStatus();
    encryptionMessage.value =
      'Encryption is on. Your budget file is now encrypted, and indiBudget will ask for this password each time it opens.';
    encryptionPassword.value = '';
    encryptionConfirmPassword.value = '';
  } catch (e) {
    encryptionError.value = encryptionSentence(e, 'Encryption could not be turned on. Your budget has not been changed.');
    console.error('Failed to enable encryption:', e);
  } finally {
    isEncryptionLoading.value = false;
  }
}

async function disableEncryption() {
  clearEncryptionMessages();

  if (!encryptionPassword.value) {
    encryptionError.value = 'Enter your password to turn encryption off.';
    return;
  }

  isEncryptionLoading.value = true;
  try {
    await api.disableEncryption(encryptionPassword.value);
    encryptionStatus.value = await api.getEncryptionStatus();
    encryptionMessage.value = 'Encryption is off. Your budget file is no longer encrypted.';
    encryptionPassword.value = '';
  } catch (e) {
    encryptionError.value = encryptionSentence(e, 'Encryption could not be turned off. Your budget is still encrypted.');
    console.error('Failed to disable encryption:', e);
  } finally {
    isEncryptionLoading.value = false;
  }
}

/**
 * Close the budget and forget its key, then reload the window so nothing read
 * from the budget is left in its memory. The window comes back on the unlock
 * screen.
 */
async function lockEncryption() {
  clearEncryptionMessages();

  // Asked afresh, so the warning names what is really connected right now.
  await sharing.refreshStatus().catch(() => {});
  const sharingStatus = sharing.status;
  let question = 'Lock indiBudget now? The budget will close, and you will need your password to open it again.';
  if (sharingStatus.hosting) {
    question =
      'Lock indiBudget now? You are hosting this budget, so everyone connected from other computers will be ' +
      'disconnected, and nobody can join until you unlock it and start hosting again.';
  } else if (sharingStatus.connected) {
    question =
      'Lock indiBudget now? You will be disconnected from the budget on ' +
      `${sharingStatus.connected_to ?? 'the other computer'}, and will need to sign in again after unlocking.`;
  }
  if (!(await askToConfirm(question))) return;

  isEncryptionLoading.value = true;
  try {
    await api.lockEncryption();
    window.location.reload();
  } catch (e) {
    encryptionError.value = encryptionSentence(e, 'indiBudget could not lock the budget.');
    console.error('Failed to lock encryption:', e);
    isEncryptionLoading.value = false;
  }
}

async function changeEncryptionPassword() {
  clearEncryptionMessages();

  if (encryptionNewPassword.value.length < 8) {
    encryptionError.value = 'The new password must be at least 8 characters long.';
    return;
  }

  isEncryptionLoading.value = true;
  try {
    await api.changeEncryptionPassword(encryptionOldPassword.value, encryptionNewPassword.value);
    encryptionMessage.value = 'Password changed. Your budget is now encrypted under the new password.';
    encryptionOldPassword.value = '';
    encryptionNewPassword.value = '';
    showChangePassword.value = false;
  } catch (e) {
    encryptionError.value = encryptionSentence(e, 'The password could not be changed.');
    console.error('Failed to change encryption password:', e);
  } finally {
    isEncryptionLoading.value = false;
  }
}

// SimpleFIN bank sync. The access URL never comes to this screen: Rust keeps
// it in the keychain and makes every request, and this screen sees only the
// connection's status and the results of a sync.
const simplefinStatus = ref<SimpleFINStatus>({
  connected: false,
  credentialStorage: null,
  lastSync: null,
  lastError: null,
  autoSync: false,
  syncInterval: 'manual',
  accountMappings: [],
  pendingReviews: 0,
});
const simplefinToken = ref('');
const simplefinMessage = ref('');
const simplefinError = ref('');
const simplefinLoading = ref(false);
const simplefinProgress = ref('');
const showAccountMapping = ref(false);
const simplefinSyncResult = ref<SimpleFINSyncReport | null>(null);
const simplefinReviews = ref<SimpleFINReviewItem[]>([]);
const simplefinStorageNote = computed(() => simplefin.describeStorage(simplefinStatus.value));

// Helper to ensure UI updates before heavy operations
function waitForPaint(): Promise<void> {
  return new Promise(resolve => {
    requestAnimationFrame(() => {
      requestAnimationFrame(() => {
        resolve();
      });
    });
  });
}

/** Commands answer with a sentence; Tauri hands it over as a plain string. */
function sentenceFrom(e: unknown, fallback: string): string {
  if (e instanceof Error && e.message) return e.message;
  if (typeof e === 'string' && e) return e;
  return fallback;
}

function clearSimplefinMessages() {
  simplefinMessage.value = '';
  simplefinError.value = '';
  simplefinProgress.value = '';
  simplefinSyncResult.value = null;
}

async function loadSimplefin() {
  try {
    simplefinStatus.value = await api.simplefinStatus();
    simplefinReviews.value =
      simplefinStatus.value.pendingReviews > 0 ? await api.simplefinReviewItems() : [];
  } catch (e) {
    // Refused while connected to someone else's budget: bank sync belongs to
    // the budget on this computer.
    simplefinError.value = sentenceFrom(e, 'Bank sync settings could not be loaded.');
  }
}

async function connectSimplefin() {
  clearSimplefinMessages();

  if (!simplefinToken.value.trim()) {
    simplefinError.value = 'Paste the setup token from your SimpleFIN Bridge account first.';
    return;
  }

  simplefinLoading.value = true;
  simplefinProgress.value = 'Connecting to SimpleFIN...';
  await nextTick();
  await waitForPaint();

  try {
    const result = await api.simplefinConnect(simplefinToken.value);
    simplefinToken.value = '';
    simplefinStatus.value = result.status;
    simplefinMessage.value = `Connected. Found ${result.accounts.length} account(s). Choose which indiBudget account each one imports into.`;
    showAccountMapping.value = true;
  } catch (e) {
    simplefinError.value = sentenceFrom(e, 'indiBudget could not connect to SimpleFIN.');
    // The token may have been claimed before a later step failed.
    await loadSimplefin();
  } finally {
    simplefinLoading.value = false;
    simplefinProgress.value = '';
  }
}

async function syncSimplefin() {
  clearSimplefinMessages();

  if (!simplefinStatus.value.connected) {
    simplefinError.value = 'SimpleFIN is not connected. Connect it first.';
    return;
  }

  const mappedAccounts = simplefinStatus.value.accountMappings.filter(m => m.indibudgetAccountId);
  if (mappedAccounts.length === 0) {
    simplefinError.value = 'No accounts are mapped. Choose an indiBudget account for at least one SimpleFIN account.';
    showAccountMapping.value = true;
    return;
  }

  simplefinLoading.value = true;
  simplefinProgress.value = 'Syncing with SimpleFIN...';
  await nextTick();
  await waitForPaint();

  try {
    const result = await api.simplefinSync(false);
    simplefinSyncResult.value = result;
    simplefinReviews.value = result.needsReview;

    const summary = `Imported ${result.imported}, skipped ${result.skippedDuplicates} already in your budget.`;
    if (result.errors.length === 0) {
      simplefinMessage.value = `Sync complete. ${summary}`;
    } else {
      simplefinError.value = `Sync finished with ${result.errors.length} problem(s). ${summary}`;
    }
  } catch (e) {
    simplefinError.value = sentenceFrom(e, 'The sync did not finish.');
  } finally {
    simplefinLoading.value = false;
    simplefinProgress.value = '';
    await loadSimplefin();
  }
}

async function refreshSimplefinAccounts() {
  clearSimplefinMessages();
  simplefinLoading.value = true;
  try {
    simplefinStatus.value = (await api.simplefinListAccounts()).status;
  } catch (e) {
    simplefinError.value = sentenceFrom(e, 'indiBudget could not fetch your accounts from SimpleFIN.');
  } finally {
    simplefinLoading.value = false;
  }
}

async function saveSimplefinPreferences() {
  const s = simplefinStatus.value;
  // Turning auto-sync on with no frequency chosen yet means daily.
  if (s.autoSync && s.syncInterval === 'manual') s.syncInterval = 'daily';
  try {
    simplefinStatus.value = await api.simplefinSavePreferences(s.autoSync, s.syncInterval, s.accountMappings);
  } catch (e) {
    simplefinError.value = sentenceFrom(e, 'Bank sync settings could not be saved.');
    await loadSimplefin();
  }
}

async function updateAccountMapping(simplefinAccountId: string, indibudgetAccountId: string | null) {
  const mapping = simplefinStatus.value.accountMappings.find(m => m.simplefinAccountId === simplefinAccountId);
  if (mapping) {
    mapping.indibudgetAccountId = indibudgetAccountId;
    await saveSimplefinPreferences();
  }
}

async function disconnectSimplefin() {
  if (await askToConfirm('Disconnect SimpleFIN? indiBudget will forget its access to your banks on this computer. Transactions already imported stay.')) {
    clearSimplefinMessages();
    try {
      simplefinStatus.value = await api.simplefinDisconnect();
      simplefinReviews.value = [];
      showAccountMapping.value = false;
      simplefinMessage.value = 'SimpleFIN disconnected.';
    } catch (e) {
      simplefinError.value = sentenceFrom(e, 'SimpleFIN could not be disconnected.');
    }
  }
}

async function resolveSimplefinReview(id: string, importIt: boolean) {
  try {
    simplefinReviews.value = await api.simplefinResolveReview(id, importIt);
    simplefinStatus.value.pendingReviews = simplefinReviews.value.length;
  } catch (e) {
    simplefinError.value = sentenceFrom(e, 'That transaction could not be updated.');
    await loadSimplefin();
  }
}

function accountName(id: string): string {
  return accountsStore.accounts.find(a => a.id === id)?.name ?? 'Unknown account';
}

function formatLastSync(dateStr: string | null): string {
  if (!dateStr) return 'Never';
  const date = new Date(dateStr);
  return date.toLocaleDateString('en-US', {
    year: 'numeric',
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}
</script>

<template>
  <div class="p-6">
    <h1 class="text-2xl font-bold text-gray-900 dark:text-white mb-6">Settings</h1>

    <div class="space-y-6">
      <!-- General Settings -->
      <div class="bg-white dark:bg-gray-800 rounded-lg shadow-sm">
        <div class="p-4 border-b border-gray-200 dark:border-gray-700">
          <h2 class="text-lg font-semibold text-gray-900 dark:text-white">General</h2>
        </div>
        <div class="p-4 space-y-4">
          <div>
            <label class="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Currency</label>
            <select
              v-model="settings.currency"
              class="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white"
            >
              <option v-for="currency in currencies" :key="currency.value" :value="currency.value">
                {{ currency.label }}
              </option>
            </select>
          </div>
          <div>
            <label class="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Date Format</label>
            <select
              v-model="settings.dateFormat"
              class="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white"
            >
              <option v-for="format in dateFormats" :key="format.value" :value="format.value">
                {{ format.label }}
              </option>
            </select>
          </div>
          <div>
            <label class="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Theme</label>
            <select
              v-model="settings.theme"
              class="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white"
            >
              <option v-for="theme in themes" :key="theme.value" :value="theme.value">
                {{ theme.label }}
              </option>
            </select>
          </div>
        </div>
      </div>

      <!-- Notifications -->
      <div class="bg-white dark:bg-gray-800 rounded-lg shadow-sm">
        <div class="p-4 border-b border-gray-200 dark:border-gray-700">
          <h2 class="text-lg font-semibold text-gray-900 dark:text-white">Notifications</h2>
        </div>
        <div class="p-4 space-y-4">
          <!-- Status message -->
          <div
            v-if="notificationStatus"
            class="px-4 py-2 rounded-lg bg-blue-50 dark:bg-blue-900/20 text-blue-700 dark:text-blue-400 text-sm"
          >
            {{ notificationStatus }}
          </div>

          <div class="flex items-center justify-between">
            <div>
              <p class="font-medium text-gray-900 dark:text-white">Upcoming Bills</p>
              <p class="text-sm text-gray-500 dark:text-gray-400">Get reminded about upcoming bill payments</p>
            </div>
            <input
              v-model="settings.notifications.upcomingBills"
              type="checkbox"
              class="w-5 h-5 rounded-sm border-gray-300 dark:border-gray-600"
            />
          </div>
          <div class="flex items-center justify-between">
            <div>
              <p class="font-medium text-gray-900 dark:text-white">Budget Alerts</p>
              <p class="text-sm text-gray-500 dark:text-gray-400">Get notified when approaching budget limits</p>
            </div>
            <input
              v-model="settings.notifications.budgetAlerts"
              type="checkbox"
              class="w-5 h-5 rounded-sm border-gray-300 dark:border-gray-600"
            />
          </div>
          <div class="flex items-center justify-between">
            <div>
              <p class="font-medium text-gray-900 dark:text-white">Goal Progress</p>
              <p class="text-sm text-gray-500 dark:text-gray-400">Receive updates on savings goal progress</p>
            </div>
            <input
              v-model="settings.notifications.goalProgress"
              type="checkbox"
              class="w-5 h-5 rounded-sm border-gray-300 dark:border-gray-600"
            />
          </div>
          <div class="flex items-center justify-between">
            <div>
              <p class="font-medium text-gray-900 dark:text-white">Show Amounts</p>
              <p class="text-sm text-gray-500 dark:text-gray-400">Include payment amounts in notifications</p>
            </div>
            <input
              v-model="settings.notifications.showAmount"
              type="checkbox"
              class="w-5 h-5 rounded-sm border-gray-300 dark:border-gray-600"
            />
          </div>
          <div>
            <label class="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">
              Reminder Days Before Due
            </label>
            <input
              v-model="settings.notifications.reminderDays"
              type="number"
              min="1"
              max="30"
              class="w-24 px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white"
            />
          </div>
          <div class="flex gap-3 pt-2">
            <button
              @click="testNotification"
              class="px-4 py-2 bg-gray-200 dark:bg-gray-700 text-gray-700 dark:text-gray-300 rounded-lg hover:bg-gray-300 dark:hover:bg-gray-600 transition-colors"
            >
              Send Test
            </button>
            <button
              @click="checkNotificationsNow"
              :disabled="isCheckingNotifications"
              class="px-4 py-2 bg-blue-600 text-white rounded-lg hover:bg-blue-700 transition-colors disabled:opacity-50"
            >
              {{ isCheckingNotifications ? 'Checking...' : 'Check Now' }}
            </button>
          </div>
        </div>
      </div>

      <!-- Security -->
      <div class="bg-white dark:bg-gray-800 rounded-lg shadow-sm">
        <div class="p-4 border-b border-gray-200 dark:border-gray-700">
          <h2 class="text-lg font-semibold text-gray-900 dark:text-white">Security</h2>
        </div>
        <div class="p-4 space-y-4">
          <!-- Status messages -->
          <div
            v-if="encryptionMessage"
            class="px-4 py-2 rounded-lg bg-green-50 dark:bg-green-900/20 text-green-700 dark:text-green-400 text-sm"
          >
            {{ encryptionMessage }}
          </div>
          <div
            v-if="encryptionError"
            class="px-4 py-2 rounded-lg bg-red-50 dark:bg-red-900/20 text-red-700 dark:text-red-400 text-sm"
          >
            {{ encryptionError }}
          </div>

          <!-- Encryption status indicator -->
          <div class="flex items-center justify-between">
            <div>
              <p class="font-medium text-gray-900 dark:text-white">Data Encryption</p>
              <p class="text-sm text-gray-500 dark:text-gray-400">
                Encrypts the whole budget file on this computer, and its journal, with AES-256 (SQLCipher)
              </p>
            </div>
            <span
              :class="[
                'px-3 py-1 rounded-full text-sm font-medium',
                encryptionStatus.enabled
                  ? encryptionStatus.unlocked
                    ? 'bg-green-100 dark:bg-green-900/30 text-green-700 dark:text-green-400'
                    : 'bg-yellow-100 dark:bg-yellow-900/30 text-yellow-700 dark:text-yellow-400'
                  : 'bg-gray-100 dark:bg-gray-700 text-gray-600 dark:text-gray-400'
              ]"
            >
              {{ encryptionStatus.enabled ? (encryptionStatus.unlocked ? 'On · Unlocked' : 'Locked') : 'Off' }}
            </span>
          </div>

          <!-- Not enabled: show enable form -->
          <div v-if="!encryptionStatus.enabled" class="space-y-3 pt-2">
            <div class="text-sm text-gray-600 dark:text-gray-400 space-y-2">
              <p>
                Turning encryption on rewrites your budget file in encrypted form, which may take a moment for a
                large budget. From then on indiBudget asks for this password every time it opens, and anyone who
                copies the file without the password sees only scrambled data.
              </p>
              <p>
                Your password is never stored. <strong class="text-gray-800 dark:text-gray-200">If you forget it,
                your budget cannot be recovered</strong> — nobody, including the people who make indiBudget, can
                open it without the password. Keep a backup somewhere safe: backups you export are separate files
                and are encrypted separately — see the backup options below.
              </p>
            </div>
            <div>
              <label class="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Password</label>
              <input
                v-model="encryptionPassword"
                type="password"
                placeholder="Enter a strong password (min 8 chars)"
                class="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white"
              />
            </div>
            <div>
              <label class="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Confirm Password</label>
              <input
                v-model="encryptionConfirmPassword"
                type="password"
                placeholder="Confirm your password"
                class="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white"
              />
            </div>
            <button
              @click="enableEncryption"
              :disabled="isEncryptionLoading"
              class="px-4 py-2 bg-blue-600 text-white rounded-lg hover:bg-blue-700 transition-colors disabled:opacity-50"
            >
              {{ isEncryptionLoading ? 'Enabling...' : 'Enable Encryption' }}
            </button>
          </div>

          <!-- Enabled and unlocked: show management options -->
          <div v-else class="space-y-4 pt-2">
            <p class="text-sm text-gray-600 dark:text-gray-400">
              Your budget file is encrypted. Your password is never stored, and without it the budget cannot be
              recovered. Locking closes the budget until the password is entered again.
            </p>
            <div class="flex gap-3">
              <button
                @click="lockEncryption"
                :disabled="isEncryptionLoading"
                class="px-4 py-2 bg-yellow-600 text-white rounded-lg hover:bg-yellow-700 transition-colors disabled:opacity-50"
              >
                Lock Now
              </button>
              <button
                @click="showChangePassword = !showChangePassword"
                class="px-4 py-2 bg-gray-200 dark:bg-gray-700 text-gray-700 dark:text-gray-300 rounded-lg hover:bg-gray-300 dark:hover:bg-gray-600 transition-colors"
              >
                Change Password
              </button>
            </div>

            <!-- Change password form -->
            <div v-if="showChangePassword" class="space-y-3 p-4 bg-gray-50 dark:bg-gray-700/50 rounded-lg">
              <div>
                <label class="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Current Password</label>
                <input
                  v-model="encryptionOldPassword"
                  type="password"
                  placeholder="Enter current password"
                  class="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white"
                />
              </div>
              <div>
                <label class="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">New Password</label>
                <input
                  v-model="encryptionNewPassword"
                  type="password"
                  placeholder="Enter new password (min 8 chars)"
                  class="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white"
                />
              </div>
              <button
                @click="changeEncryptionPassword"
                :disabled="isEncryptionLoading"
                class="px-4 py-2 bg-blue-600 text-white rounded-lg hover:bg-blue-700 transition-colors disabled:opacity-50"
              >
                {{ isEncryptionLoading ? 'Changing...' : 'Change Password' }}
              </button>
            </div>

            <!-- Disable encryption -->
            <div class="pt-4 border-t border-gray-200 dark:border-gray-600">
              <p class="text-sm text-gray-600 dark:text-gray-400 mb-3">
                To turn encryption off, enter your password. Your budget file will be rewritten unencrypted.
              </p>
              <div class="flex gap-3">
                <input
                  v-model="encryptionPassword"
                  type="password"
                  placeholder="Enter password to disable"
                  class="flex-1 px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white"
                />
                <button
                  @click="disableEncryption"
                  :disabled="isEncryptionLoading"
                  class="px-4 py-2 bg-red-600 text-white rounded-lg hover:bg-red-700 transition-colors disabled:opacity-50"
                >
                  {{ isEncryptionLoading ? 'Disabling...' : 'Disable' }}
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>

      <!-- Data Management -->
      <div class="bg-white dark:bg-gray-800 rounded-lg shadow-sm">
        <div class="p-4 border-b border-gray-200 dark:border-gray-700">
          <h2 class="text-lg font-semibold text-gray-900 dark:text-white">Data Management</h2>
        </div>
        <div class="p-4 space-y-4">
          <!-- Backup reminder warning -->
          <div
            v-if="backupOverdue"
            class="px-4 py-3 rounded-lg bg-yellow-50 dark:bg-yellow-900/20 border border-yellow-200 dark:border-yellow-800"
          >
            <div class="flex items-start gap-3">
              <svg class="w-5 h-5 text-yellow-600 dark:text-yellow-400 mt-0.5 shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M12 9v2m0 4h.01m-6.938 4h13.856c1.54 0 2.502-1.667 1.732-3L13.732 4c-.77-1.333-2.694-1.333-3.464 0L3.34 16c-.77 1.333.192 3 1.732 3z" />
              </svg>
              <div class="flex-1">
                <p class="font-medium text-yellow-800 dark:text-yellow-200">
                  {{ daysSinceBackup < 0 ? 'You have never backed up your data!' : `It's been ${daysSinceBackup} days since your last backup` }}
                </p>
                <p class="text-sm text-yellow-700 dark:text-yellow-300 mt-1">
                  Regular backups protect your financial data from loss. Consider exporting a backup now.
                </p>
              </div>
            </div>
          </div>

          <!-- Status messages -->
          <div
            v-if="backupMessage"
            class="px-4 py-2 rounded-lg bg-green-50 dark:bg-green-900/20 text-green-700 dark:text-green-400 text-sm"
          >
            {{ backupMessage }}
          </div>
          <div
            v-if="backupError"
            class="px-4 py-2 rounded-lg bg-red-50 dark:bg-red-900/20 text-red-700 dark:text-red-400 text-sm"
          >
            {{ backupError }}
          </div>

          <!-- Last backup info -->
          <div class="flex items-center justify-between py-2 px-3 bg-gray-50 dark:bg-gray-700/50 rounded-lg">
            <span class="text-sm text-gray-600 dark:text-gray-400">Last backup:</span>
            <span class="text-sm font-medium text-gray-900 dark:text-white">{{ formatLastBackupDate() }}</span>
          </div>

          <div class="space-y-3">
            <div class="flex items-center justify-between">
              <div>
                <p class="font-medium text-gray-900 dark:text-white">Export Data</p>
                <p class="text-sm text-gray-500 dark:text-gray-400">Save every account, transaction, budget and goal to a backup file</p>
              </div>
              <button
                @click="exportData"
                :disabled="isBackupLoading"
                :class="[
                  'px-4 py-2 text-white rounded-lg transition-colors disabled:opacity-50',
                  backupOverdue ? 'bg-yellow-600 hover:bg-yellow-700' : 'bg-blue-600 hover:bg-blue-700'
                ]"
              >
                {{ isBackupLoading ? 'Working...' : 'Export' }}
              </button>
            </div>

            <label class="flex items-center gap-2 text-sm text-gray-900 dark:text-white">
              <input
                v-model="protectBackup"
                type="checkbox"
                class="w-4 h-4 rounded-sm border-gray-300 dark:border-gray-600"
              />
              Protect the backup with a password
            </label>
            <div v-if="protectBackup" class="space-y-2">
              <input
                v-model="backupPassword"
                type="password"
                autocomplete="new-password"
                placeholder="Backup password"
                aria-label="Backup password"
                class="w-full px-3 py-2 text-sm border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white"
              />
              <input
                v-model="backupPasswordConfirm"
                type="password"
                autocomplete="new-password"
                placeholder="Type it again"
                aria-label="Confirm backup password"
                class="w-full px-3 py-2 text-sm border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white"
              />
              <p class="text-xs text-gray-500 dark:text-gray-400">{{ PASSWORD_WARNING }}</p>
            </div>
            <p
              v-else
              class="px-3 py-2 rounded-lg text-xs bg-yellow-50 dark:bg-yellow-900/20 text-yellow-800 dark:text-yellow-200"
            >
              {{ PLAINTEXT_WARNING }}
            </p>

            <details class="text-xs text-gray-500 dark:text-gray-400">
              <summary class="cursor-pointer">What a backup does not include</summary>
              <p class="mt-2">{{ NEVER_RESTORED }}</p>
            </details>
          </div>
          <div class="flex items-center justify-between">
            <div>
              <p class="font-medium text-gray-900 dark:text-white">Import Data</p>
              <p class="text-sm text-gray-500 dark:text-gray-400">
                Restore from a backup. Into an empty budget it makes an exact copy; into one with data it adds only what is missing. You will see which before anything changes.
              </p>
            </div>
            <button
              @click="importData"
              :disabled="isBackupLoading || restorePath !== null"
              class="px-4 py-2 bg-gray-200 dark:bg-gray-700 text-gray-700 dark:text-gray-300 rounded-lg hover:bg-gray-300 dark:hover:bg-gray-600 transition-colors disabled:opacity-50"
            >
              Import
            </button>
          </div>
          <BackupRestoreDialog :path="restorePath" @close="restorePath = null" @restored="onRestored" />

          <!-- Backup reminder settings -->
          <div class="pt-4 border-t border-gray-200 dark:border-gray-700">
            <h3 class="text-sm font-medium text-gray-700 dark:text-gray-300 mb-3">Backup Reminders</h3>
            <div class="space-y-3">
              <div class="flex items-center justify-between">
                <div>
                  <p class="text-sm text-gray-900 dark:text-white">Enable Backup Reminders</p>
                  <p class="text-xs text-gray-500 dark:text-gray-400">Show warnings when backups are overdue</p>
                </div>
                <input
                  v-model="settings.backup.reminderEnabled"
                  type="checkbox"
                  class="w-5 h-5 rounded-sm border-gray-300 dark:border-gray-600"
                  @change="checkBackupStatus()"
                />
              </div>
              <div v-if="settings.backup.reminderEnabled" class="flex items-center gap-3">
                <label class="text-sm text-gray-600 dark:text-gray-400">Remind me if no backup in</label>
                <select
                  v-model="settings.backup.reminderDays"
                  class="px-3 py-1.5 text-sm border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white"
                  @change="checkBackupStatus()"
                >
                  <option :value="1">1 day</option>
                  <option :value="3">3 days</option>
                  <option :value="7">7 days</option>
                  <option :value="14">14 days</option>
                  <option :value="30">30 days</option>
                </select>
              </div>
            </div>
          </div>
        </div>
      </div>

      <!-- SimpleFIN Bank Sync -->
      <div class="bg-white dark:bg-gray-800 rounded-lg shadow-sm">
        <div class="p-4 border-b border-gray-200 dark:border-gray-700">
          <div class="flex items-center gap-3">
            <h2 class="text-lg font-semibold text-gray-900 dark:text-white">Bank Sync</h2>
            <span class="px-2 py-0.5 text-xs font-medium bg-blue-100 dark:bg-blue-900/30 text-blue-700 dark:text-blue-400 rounded-sm">SimpleFIN</span>
          </div>
        </div>
        <div class="p-4 space-y-4">
          <!-- Info box -->
          <div class="px-4 py-3 rounded-lg bg-blue-50 dark:bg-blue-900/20 border border-blue-200 dark:border-blue-800">
            <p class="text-sm text-blue-800 dark:text-blue-200">
              <strong>SimpleFIN</strong> is a privacy-focused bank aggregation service (~$1.50/month).
              Your bank credentials stay with SimpleFIN - indiBudget only receives transactions.
            </p>
            <a
              href="https://simplefin.org"
              target="_blank"
              class="inline-flex items-center gap-1 mt-2 text-sm text-blue-600 dark:text-blue-400 hover:underline"
            >
              Learn more at simplefin.org
              <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M10 6H6a2 2 0 00-2 2v10a2 2 0 002 2h10a2 2 0 002-2v-4M14 4h6m0 0v6m0-6L10 14" />
              </svg>
            </a>
          </div>

          <!-- Status messages -->
          <div
            v-if="simplefinMessage"
            class="px-4 py-2 rounded-lg bg-green-50 dark:bg-green-900/20 text-green-700 dark:text-green-400 text-sm"
          >
            {{ simplefinMessage }}
          </div>
          <div
            v-if="simplefinError"
            class="px-4 py-2 rounded-lg bg-red-50 dark:bg-red-900/20 text-red-700 dark:text-red-400 text-sm"
          >
            {{ simplefinError }}
          </div>
          <div
            v-if="simplefinProgress"
            class="px-4 py-2 rounded-lg bg-blue-50 dark:bg-blue-900/20 text-blue-700 dark:text-blue-400 text-sm flex items-center gap-2"
          >
            <svg class="animate-spin h-4 w-4" fill="none" viewBox="0 0 24 24">
              <circle class="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" stroke-width="4"></circle>
              <path class="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8V0C5.373 0 0 5.373 0 12h4zm2 5.291A7.962 7.962 0 014 12H0c0 3.042 1.135 5.824 3 7.938l3-2.647z"></path>
            </svg>
            {{ simplefinProgress }}
          </div>

          <!-- Not connected: show setup form -->
          <div v-if="!simplefinStatus.connected" class="space-y-4">
            <div>
              <label class="block text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">
                SimpleFIN Setup Token
              </label>
              <input
                v-model="simplefinToken"
                type="password"
                autocomplete="off"
                placeholder="Paste your setup token from SimpleFIN Bridge"
                class="w-full px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white font-mono text-sm"
              />
              <p class="mt-1 text-xs text-gray-500 dark:text-gray-400">
                Create a setup token in your SimpleFIN Bridge account after connecting your banks. It works once:
                indiBudget exchanges it for access that is kept in this computer's keychain.
              </p>
            </div>
            <button
              @click="connectSimplefin"
              :disabled="simplefinLoading"
              class="px-4 py-2 bg-blue-600 text-white rounded-lg hover:bg-blue-700 transition-colors disabled:opacity-50 flex items-center gap-2"
            >
              <svg v-if="simplefinLoading" class="animate-spin h-4 w-4" fill="none" viewBox="0 0 24 24">
                <circle class="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" stroke-width="4"></circle>
                <path class="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8V0C5.373 0 0 5.373 0 12h4z"></path>
              </svg>
              {{ simplefinLoading ? 'Connecting...' : 'Connect SimpleFIN' }}
            </button>
          </div>

          <!-- Connected: show status and sync options -->
          <div v-else class="space-y-4">
            <!-- Connection status -->
            <div class="flex items-center justify-between py-2 px-3 bg-green-50 dark:bg-green-900/20 rounded-lg border border-green-200 dark:border-green-800">
              <div class="flex items-center gap-2">
                <svg class="w-5 h-5 text-green-600 dark:text-green-400" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                  <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M9 12l2 2 4-4m6 2a9 9 0 11-18 0 9 9 0 0118 0z" />
                </svg>
                <span class="text-sm font-medium text-green-700 dark:text-green-400">SimpleFIN Connected</span>
              </div>
              <span class="text-sm text-gray-500 dark:text-gray-400">
                {{ simplefinStatus.accountMappings.filter(m => m.indibudgetAccountId).length }} of {{ simplefinStatus.accountMappings.length }} accounts mapped
              </span>
            </div>

            <!-- Where the credential is kept -->
            <p
              v-if="simplefinStorageNote"
              :class="simplefinStatus.credentialStorage === 'database'
                ? 'px-3 py-2 rounded-lg bg-amber-50 dark:bg-amber-900/20 text-amber-800 dark:text-amber-300 text-sm'
                : 'text-xs text-gray-500 dark:text-gray-400'"
            >
              {{ simplefinStorageNote }}
            </p>

            <!-- Last sync info -->
            <div class="flex items-center justify-between py-2 px-3 bg-gray-50 dark:bg-gray-700/50 rounded-lg">
              <span class="text-sm text-gray-600 dark:text-gray-400">Last sync:</span>
              <span class="text-sm font-medium text-gray-900 dark:text-white">{{ formatLastSync(simplefinStatus.lastSync) }}</span>
            </div>
            <p v-if="simplefinStatus.lastError && !simplefinError" class="text-sm text-red-600 dark:text-red-400">
              The last sync did not finish: {{ simplefinStatus.lastError }}
            </p>

            <!-- Action buttons -->
            <div class="flex flex-wrap gap-3">
              <button
                @click="syncSimplefin"
                :disabled="simplefinLoading"
                class="px-4 py-2 bg-blue-600 text-white rounded-lg hover:bg-blue-700 transition-colors disabled:opacity-50 flex items-center gap-2"
              >
                <svg v-if="simplefinLoading" class="animate-spin h-4 w-4" fill="none" viewBox="0 0 24 24">
                  <circle class="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" stroke-width="4"></circle>
                  <path class="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8V0C5.373 0 0 5.373 0 12h4z"></path>
                </svg>
                <svg v-else class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                  <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M4 4v5h.582m15.356 2A8.001 8.001 0 004.582 9m0 0H9m11 11v-5h-.581m0 0a8.003 8.003 0 01-15.357-2m15.357 2H15" />
                </svg>
                {{ simplefinLoading ? 'Syncing...' : 'Sync Now' }}
              </button>
              <button
                @click="showAccountMapping = true"
                class="px-4 py-2 bg-gray-200 dark:bg-gray-700 text-gray-700 dark:text-gray-300 rounded-lg hover:bg-gray-300 dark:hover:bg-gray-600 transition-colors"
              >
                Manage Account Mapping
              </button>
              <button
                @click="disconnectSimplefin"
                class="px-4 py-2 text-red-600 dark:text-red-400 hover:bg-red-50 dark:hover:bg-red-900/20 rounded-lg transition-colors"
              >
                Disconnect
              </button>
            </div>

            <!-- Sync results -->
            <div v-if="simplefinSyncResult" class="pt-2">
              <p class="text-sm text-gray-600 dark:text-gray-400">
                Last sync: {{ simplefinSyncResult.imported }} imported, {{ simplefinSyncResult.skippedDuplicates }} already in your budget<span v-if="simplefinSyncResult.skippedPending">, {{ simplefinSyncResult.skippedPending }} still pending at the bank</span>
              </p>
              <div v-if="simplefinSyncResult.errors.length > 0" class="mt-2 text-sm text-red-600 dark:text-red-400">
                <p class="font-medium">Problems:</p>
                <ul class="list-disc list-inside">
                  <li v-for="(error, i) in simplefinSyncResult.errors.slice(0, 5)" :key="i">{{ error }}</li>
                  <li v-if="simplefinSyncResult.errors.length > 5">
                    ...and {{ simplefinSyncResult.errors.length - 5 }} more
                  </li>
                </ul>
              </div>
            </div>

            <!-- Rows held back because they look like ones already in the budget -->
            <div v-if="simplefinReviews.length > 0" class="pt-4 border-t border-gray-200 dark:border-gray-700">
              <h3 class="text-sm font-medium text-gray-700 dark:text-gray-300 mb-1">Needs Review</h3>
              <p class="text-xs text-gray-500 dark:text-gray-400 mb-3">
                These look like transactions already in your budget, so they were not imported. Import any that are
                genuinely separate; skip the rest. Either way, later syncs will not ask again.
              </p>
              <ul class="space-y-2">
                <li
                  v-for="item in simplefinReviews"
                  :key="item.id"
                  class="flex items-start justify-between gap-3 p-3 bg-amber-50 dark:bg-amber-900/20 rounded-lg"
                >
                  <div class="text-sm">
                    <p class="font-medium text-gray-900 dark:text-white">
                      {{ item.description }}
                      <span class="font-normal text-gray-600 dark:text-gray-400">
                        · {{ item.transaction_type === 'expense' ? '−' : '+' }}{{ item.amount }} · {{ item.date }}
                      </span>
                    </p>
                    <p class="text-xs text-gray-500 dark:text-gray-400">
                      {{ accountName(item.account_id) }}<span v-if="item.matched_description">; looks like “{{ item.matched_description }}”</span><span v-if="!item.has_provider_id">; the bank sent no ID for it</span>
                    </p>
                  </div>
                  <div class="flex gap-2 shrink-0">
                    <button
                      @click="resolveSimplefinReview(item.id, true)"
                      class="px-3 py-1 text-sm bg-blue-600 text-white rounded-lg hover:bg-blue-700 transition-colors"
                    >
                      Import
                    </button>
                    <button
                      @click="resolveSimplefinReview(item.id, false)"
                      class="px-3 py-1 text-sm bg-gray-200 dark:bg-gray-700 text-gray-700 dark:text-gray-300 rounded-lg hover:bg-gray-300 dark:hover:bg-gray-600 transition-colors"
                    >
                      Skip
                    </button>
                  </div>
                </li>
              </ul>
            </div>

            <!-- Auto-sync settings -->
            <div class="pt-4 border-t border-gray-200 dark:border-gray-700">
              <h3 class="text-sm font-medium text-gray-700 dark:text-gray-300 mb-3">Auto-Sync Settings</h3>
              <div class="space-y-3">
                <div class="flex items-center justify-between">
                  <div>
                    <p class="text-sm text-gray-900 dark:text-white">Enable Auto-Sync</p>
                    <p class="text-xs text-gray-500 dark:text-gray-400">Sync automatically while indiBudget is open, when the chosen interval has passed</p>
                  </div>
                  <input
                    v-model="simplefinStatus.autoSync"
                    type="checkbox"
                    class="w-5 h-5 rounded-sm border-gray-300 dark:border-gray-600"
                    @change="saveSimplefinPreferences"
                  />
                </div>
                <div v-if="simplefinStatus.autoSync" class="flex items-center gap-3">
                  <label class="text-sm text-gray-600 dark:text-gray-400">Sync frequency:</label>
                  <select
                    v-model="simplefinStatus.syncInterval"
                    class="px-3 py-1.5 text-sm border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white"
                    @change="saveSimplefinPreferences"
                  >
                    <option value="daily">Daily</option>
                    <option value="weekly">Weekly</option>
                  </select>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>

      <!-- Account Mapping Modal -->
      <div
        v-if="showAccountMapping"
        class="fixed inset-0 bg-black bg-opacity-50 flex items-center justify-center z-50"
        @click.self="showAccountMapping = false"
      >
        <div class="bg-white dark:bg-gray-800 rounded-lg shadow-xl max-w-2xl w-full mx-4 max-h-[80vh] overflow-hidden">
          <div class="p-4 border-b border-gray-200 dark:border-gray-700 flex justify-between items-center">
            <h3 class="text-lg font-semibold text-gray-900 dark:text-white">Map SimpleFIN Accounts</h3>
            <button
              @click="showAccountMapping = false"
              class="text-gray-500 hover:text-gray-700 dark:hover:text-gray-300"
            >
              <svg class="w-6 h-6" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M6 18L18 6M6 6l12 12" />
              </svg>
            </button>
          </div>
          <div class="p-4 overflow-y-auto max-h-[60vh]">
            <p class="text-sm text-gray-600 dark:text-gray-400 mb-4">
              Map each SimpleFIN account to an indiBudget account. Transactions will be imported from mapped accounts only.
            </p>
            <p v-if="simplefinError" class="mb-4 px-3 py-2 rounded-lg bg-red-50 dark:bg-red-900/20 text-red-700 dark:text-red-400 text-sm">
              {{ simplefinError }}
            </p>

            <div v-if="simplefinStatus.accountMappings.length === 0" class="text-center py-8 text-gray-500 space-y-3">
              <p>No accounts yet.</p>
              <button
                @click="refreshSimplefinAccounts"
                :disabled="simplefinLoading"
                class="px-4 py-2 bg-blue-600 text-white rounded-lg hover:bg-blue-700 transition-colors disabled:opacity-50"
              >
                {{ simplefinLoading ? 'Fetching...' : 'Fetch accounts from SimpleFIN' }}
              </button>
            </div>

            <div v-else class="space-y-4">
              <div
                v-for="mapping in simplefinStatus.accountMappings"
                :key="mapping.simplefinAccountId"
                class="p-4 bg-gray-50 dark:bg-gray-700/50 rounded-lg"
              >
                <div class="flex items-start justify-between gap-4">
                  <div class="flex-1">
                    <p class="font-medium text-gray-900 dark:text-white">{{ mapping.simplefinAccountName }}</p>
                    <p class="text-sm text-gray-500 dark:text-gray-400">{{ mapping.simplefinInstitution }}</p>
                  </div>
                  <div class="flex items-center gap-2">
                    <svg class="w-5 h-5 text-gray-400" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                      <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M17 8l4 4m0 0l-4 4m4-4H3" />
                    </svg>
                    <select
                      :value="mapping.indibudgetAccountId || ''"
                      @change="updateAccountMapping(mapping.simplefinAccountId, ($event.target as HTMLSelectElement).value || null)"
                      class="px-3 py-2 border border-gray-300 dark:border-gray-600 rounded-lg bg-white dark:bg-gray-700 text-gray-900 dark:text-white text-sm min-w-[200px]"
                    >
                      <option value="">Skip (don't import)</option>
                      <option
                        v-for="account in accountsStore.accounts"
                        :key="account.id"
                        :value="account.id"
                      >
                        {{ account.name }} ({{ account.account_type }})
                      </option>
                    </select>
                  </div>
                </div>
              </div>
            </div>
          </div>
          <div class="p-4 border-t border-gray-200 dark:border-gray-700 flex justify-end gap-3">
            <button
              @click="showAccountMapping = false"
              class="px-4 py-2 bg-gray-200 dark:bg-gray-700 text-gray-700 dark:text-gray-300 rounded-lg hover:bg-gray-300 dark:hover:bg-gray-600 transition-colors"
            >
              Close
            </button>
            <button
              @click="showAccountMapping = false; syncSimplefin()"
              class="px-4 py-2 bg-blue-600 text-white rounded-lg hover:bg-blue-700 transition-colors"
            >
              Save & Sync
            </button>
          </div>
        </div>
      </div>

      <!-- Save Button -->
      <div class="flex justify-end">
        <button
          @click="saveSettings"
          class="px-6 py-2 bg-blue-600 text-white rounded-lg hover:bg-blue-700 transition-colors"
        >
          Save Settings
        </button>
      </div>
    </div>
  </div>
</template>
