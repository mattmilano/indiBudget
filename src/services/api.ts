// Every call goes through the one door in lib/rpc, which decides whether it
// runs against this machine or travels to the computer hosting the budget.
import { invoke, invokeLocal } from '../lib/rpc';
import type {
  Account,
  CreateAccountRequest,
  Transaction,
  CreateTransactionRequest,
  CreateTransferRequest,
  TransferResult,
  TransactionFilter,
  Category,
  CreateCategoryRequest,
  Budget,
  CreateBudgetRequest,
  BudgetStatus,
  RecurringTransaction,
  UpdateRecurringRequest,
  CreateRecurringRequest,
  UpcomingRecurring,
  DetectedRecurring,
  CancelledSubscription,
  SavingsSummary,
  SavingsGoal,
  CreateGoalRequest,
  CalendarEvent,
  ImportMapping,
  RawTransaction,
  ImportResult,
  SpendingByCategory,
  MonthlyTrend,
  CashFlowReport,
  CategoryRule,
  BillReminder,
  EncryptionStatus,
  BackupMetadata,
  BackupFileInfo,
  RestoreReport,
  AutoCategorizeResult,
  BatchCategorizeResult,
  UserCategoryRule,
  SplitPart,
  SimpleFINStatus,
  SimpleFINAccount,
  SimpleFINAccountMapping,
  SimpleFINSyncInterval,
  SimpleFINSyncReport,
  SimpleFINReviewItem,
  SplitResult,
  PayeeSummary,
  TransactionPage,
} from '../types';

/**
 * The arguments for a save, with the version the form started from.
 *
 * `expected_row_version` travels beside `request`, not inside it, because the
 * boundary checks it before the request is applied. Leaving it out keeps the
 * older last-write-wins behaviour, for callers with no form to protect.
 */
function versioned<R>(request: R, expectedRowVersion?: number) {
  return expectedRowVersion === undefined
    ? { request }
    : { request, expected_row_version: expectedRowVersion };
}

// Initialization
/** What startup found: an encrypted budget waits, locked, for its password. */
export interface Startup {
  locked: boolean;
}

export const initApp = () => invoke<Startup>('init_app');
export const getDatabasePath = () => invoke<string>('get_database_path');

// About where *this* computer keeps its budget, so always asked locally — even
// while connected to someone else's.
export const getLocationWarning = () => invokeLocal<string | null>('get_location_warning');
export const dismissLocationWarning = () => invokeLocal<void>('dismiss_location_warning');
export const getTransactionCount = () => invoke<number>('get_transaction_count');

// Accounts
export const createAccount = (request: CreateAccountRequest) =>
  invoke<Account>('create_account', { request });

export const getAccounts = () => invoke<Account[]>('get_accounts');

export const getAccount = (id: string) => invoke<Account>('get_account', { id });

export const updateAccount = (
  request: Partial<Account> & { id: string },
  expectedRowVersion?: number
) => invoke<Account>('update_account', versioned(request, expectedRowVersion));

export const deleteAccount = (id: string) => invoke<void>('delete_account', { id });

// Transactions
export const createTransaction = (request: CreateTransactionRequest) =>
  invoke<Transaction>('create_transaction', { request });

export const getTransactions = (filter: TransactionFilter = {}) =>
  invoke<Transaction[]>('get_transactions', { filter });

export const getTransaction = (id: string) => invoke<Transaction>('get_transaction', { id });

/** Every payee with its totals, summed where the budget is kept. */
export const getPayeeSummaries = () => invoke<PayeeSummary[]>('get_payee_summaries');

/**
 * One page of the rows matching `filter`, newest first, with the count and
 * totals of every match. The host filters and totals, so only the page
 * travels: a whole budget's list can be larger than one message to another
 * computer may be. The host sends at most `MAX_PAGE_ROWS` rows.
 */
export const getTransactionsPage = (filter: TransactionFilter, offset: number, limit: number) =>
  invoke<TransactionPage>('get_transactions_page', { filter, page: { offset, limit } });

export const updateTransaction = (
  request: Partial<Transaction> & { id: string },
  expectedRowVersion?: number
) => invoke<Transaction>('update_transaction', versioned(request, expectedRowVersion));

export const deleteTransaction = (id: string) => invoke<void>('delete_transaction', { id });

// Transfers (creates linked transactions between two accounts)
export const createTransfer = (request: CreateTransferRequest) =>
  invoke<TransferResult>('create_transfer', { request });

// Categories
export const getCategories = () => invoke<Category[]>('get_categories');

export const getCategory = (id: string) => invoke<Category>('get_category', { id });

export const createCategory = (request: CreateCategoryRequest) =>
  invoke<Category>('create_category', { request });

export const updateCategory = (
  request: Partial<Category> & { id: string },
  expectedRowVersion?: number
) => invoke<Category>('update_category', versioned(request, expectedRowVersion));

export const deleteCategory = (id: string) => invoke<void>('delete_category', { id });

// Budgets
export const createBudget = (request: CreateBudgetRequest) =>
  invoke<Budget>('create_budget', { request });

export const getBudgets = () => invoke<Budget[]>('get_budgets');

export const getBudgetStatus = (asOfDate?: string) =>
  invoke<BudgetStatus[]>('get_budget_status', { asOfDate });

// Recurring Transactions
export const createRecurring = (request: CreateRecurringRequest) =>
  invoke<RecurringTransaction>('create_recurring', { request });

export const getRecurring = () => invoke<RecurringTransaction[]>('get_recurring');

export const getUpcomingRecurring = (days?: number) =>
  invoke<UpcomingRecurring[]>('get_upcoming_recurring', { days });

export const detectRecurringPatterns = () =>
  invoke<DetectedRecurring[]>('detect_recurring_patterns');

export const createRecurringFromDetected = (detected: DetectedRecurring) =>
  invoke<RecurringTransaction>('create_recurring_from_detected', { detected });

export const deactivateRecurring = (id: string, reason?: string) =>
  invoke<CancelledSubscription>('deactivate_recurring', { id, reason });

export const getCancelledSubscriptions = () =>
  invoke<CancelledSubscription[]>('get_cancelled_subscriptions');

export const getSavingsSummary = () =>
  invoke<SavingsSummary>('get_savings_summary');

// Goals
export const createGoal = (request: CreateGoalRequest) =>
  invoke<SavingsGoal>('create_goal', { request });

export const getGoals = () => invoke<SavingsGoal[]>('get_goals');

export const updateGoalProgress = (id: string, amount: string) =>
  invoke<void>('update_goal_progress', { id, amount });

export const updateGoal = (
  request: Partial<SavingsGoal> & { id: string },
  expectedRowVersion?: number
) => invoke<SavingsGoal>('update_goal', versioned(request, expectedRowVersion));

export const deleteGoal = (id: string) => invoke<void>('delete_goal', { id });

// Import
export const detectImportColumns = (path: string) =>
  invoke<string[]>('detect_import_columns', { path });

export const previewImport = (path: string, mapping: ImportMapping) =>
  invoke<RawTransaction[]>('preview_import', { path, mapping });

export const importTransactions = (path: string, accountId: string, mapping: ImportMapping) =>
  invoke<ImportResult>('import_transactions', { path, accountId, mapping });

// Reports
export const getSpendingByCategory = (startDate?: string, endDate?: string) =>
  invoke<SpendingByCategory[]>('get_spending_by_category', { startDate, endDate });

export const getMonthlyTrends = (months?: number) =>
  invoke<MonthlyTrend[]>('get_monthly_trends', { months });

export const getCashFlowReport = (startDate: string, endDate: string) =>
  invoke<CashFlowReport>('get_cash_flow_report', { startDate, endDate });

// Calendar
export const getCalendarEvents = (startDate: string, endDate: string) =>
  invoke<CalendarEvent[]>('get_calendar_events', { startDate, endDate });

// Category Rules
export const createCategoryRule = (categoryId: string, pattern: string, field?: string) =>
  invoke<CategoryRule>('create_category_rule', { categoryId, pattern, field });

export const getCategoryRules = () => invoke<CategoryRule[]>('get_category_rules');

// User Category Rules (custom rules created by batch categorization)
export const getUserCategoryRules = () => invoke<UserCategoryRule[]>('get_user_category_rules');

export const deleteUserCategoryRule = (ruleId: string) =>
  invoke<boolean>('delete_user_category_rule', { ruleId });

// Auto-Categorize
export const autoCategorizeTransactions = () =>
  invoke<AutoCategorizeResult>('auto_categorize_transactions');

// Batch Categorize - also saves the keyword as a rule for future auto-categorization
export const batchCategorizeTransactions = (keyword: string, categoryId: string, matchUncategorizedOnly: boolean, saveRule: boolean = true) =>
  invoke<BatchCategorizeResult>('batch_categorize_transactions', { keyword, categoryId, matchUncategorizedOnly, saveRule });

// Notifications
export const getBillReminders = (daysAhead?: number) =>
  invoke<BillReminder[]>('get_bill_reminders', { daysAhead });

export const sendBillNotification = (title: string, body: string) =>
  invoke<void>('send_bill_notification', { title, body });

/**
 * Raise reminders for bills coming due. `onlyNew` skips any bill already
 * announced for the same due date, so scheduled checks never repeat one.
 */
export const checkAndSendNotifications = (daysBefore: number, showAmount: boolean, onlyNew = false) =>
  invoke<number>('check_and_send_notifications', { daysBefore, showAmount, onlyNew });

// Encryption
//
// Status, unlocking and locking are about this computer's own budget file, so
// they are always asked locally — even while connected to someone else's
// budget, which locking disconnects from. Turning encryption on or off and
// changing the password go through the door like any host-only command, so
// they are refused while connected rather than quietly applied to this
// computer's budget instead of the one on screen.
export const getEncryptionStatus = () =>
  invokeLocal<EncryptionStatus>('get_encryption_status');

export const enableEncryption = (password: string) =>
  invoke<void>('enable_encryption', { password });

export const disableEncryption = (password: string) =>
  invoke<void>('disable_encryption', { password });

/** Resolves to a sentence to show before carrying on, if there is one. */
export const unlockEncryption = (password: string) =>
  invokeLocal<string | null>('unlock_encryption', { password });

export const lockEncryption = () =>
  invokeLocal<void>('lock_encryption');

export const changeEncryptionPassword = (oldPassword: string, newPassword: string) =>
  invoke<void>('change_encryption_password', { oldPassword, newPassword });

// Backup
//
// A password, when given, encrypts the export; without one the file is plain
// JSON that anyone holding it can read. Restores return what actually
// happened, record by record, not what the file claims to hold.
export const exportBackup = (path: string, password?: string) =>
  invoke<BackupMetadata>('export_backup', { path, password: password ?? null });

export const importBackup = (path: string, password?: string) =>
  invoke<RestoreReport>('import_backup', { path, password: password ?? null });

/** What restoring would do, checked in full and then undone. Changes nothing. */
export const previewBackupImport = (path: string, password?: string) =>
  invoke<RestoreReport>('preview_backup_import', { path, password: password ?? null });

export const getBackupInfo = (path: string) =>
  invoke<BackupFileInfo>('get_backup_info', { path });

export const getDefaultBackupPath = () =>
  invoke<string>('get_default_backup_path');

// App Settings (secure storage for sensitive config like SimpleFIN)
export const getSetting = (key: string) =>
  invoke<string | null>('get_setting', { key });

export const setSetting = (key: string, value: string) =>
  invoke<void>('set_setting', { key, value });

export const deleteSetting = (key: string) =>
  invoke<void>('delete_setting', { key });

// Missing API wrappers for backend commands
export const getBudget = (id: string) => invoke<Budget>('get_budget', { id });

export const updateBudget = (
  request: Partial<Budget> & { id: string },
  expectedRowVersion?: number
) => invoke<Budget>('update_budget', versioned(request, expectedRowVersion));

export const deleteBudget = (id: string) => invoke<void>('delete_budget', { id });

export const getRecurringById = (id: string) =>
  invoke<RecurringTransaction>('get_recurring_by_id', { id });

export const updateRecurring = (
  request: UpdateRecurringRequest,
  expectedRowVersion?: number
) => invoke<RecurringTransaction>('update_recurring', versioned(request, expectedRowVersion));

export const getGoal = (id: string) => invoke<SavingsGoal>('get_goal', { id });

// Split Transactions
//
// Each of these is one command on the host and one change to the database:
// marking the parent and writing its parts either all land or none do.

/** Split a transaction into parts, or replace the parts it already has. */
export const createSplitTransaction = (
  parentTransactionId: string,
  parts: SplitPart[],
  expectedRowVersion?: number
) =>
  invoke<SplitResult>(
    'split_transaction',
    versioned({ parent_transaction_id: parentTransactionId, parts }, expectedRowVersion)
  );

export const getSplitParts = (parentTransactionId: string) =>
  invoke<Transaction[]>('get_split_parts', { parentTransactionId });

/** Remove a split's parts and let the original transaction count again. */
export const unsplitTransaction = (parentTransactionId: string, expectedRowVersion?: number) =>
  invoke<Transaction>(
    'remove_split',
    expectedRowVersion === undefined
      ? { parentTransactionId }
      : { parentTransactionId, expected_row_version: expectedRowVersion }
  );

// Bank sync (SimpleFIN). Host-only: the credential lives in this computer's
// keychain and every request to SimpleFIN is made from Rust. `invoke` refuses
// these while connected to someone else's budget, which is right: an import
// would land in this computer's budget, not the one on screen.
export const simplefinStatus = () => invoke<SimpleFINStatus>('simplefin_status');

/** Connect with a setup token (or an access URL from an older version). */
export const simplefinConnect = (token: string) =>
  invoke<{ status: SimpleFINStatus; accounts: SimpleFINAccount[] }>('simplefin_connect', { token });

export const simplefinListAccounts = () =>
  invoke<{ status: SimpleFINStatus; accounts: SimpleFINAccount[] }>('simplefin_list_accounts');

export const simplefinSavePreferences = (
  autoSync: boolean,
  syncInterval: SimpleFINSyncInterval,
  accountMappings: SimpleFINAccountMapping[]
) =>
  invoke<SimpleFINStatus>('simplefin_save_preferences', { autoSync, syncInterval, accountMappings });

/** `automatic` syncs only when the saved interval says one is due. */
export const simplefinSync = (automatic = false) =>
  invoke<SimpleFINSyncReport>('simplefin_sync', { automatic });

export const simplefinDisconnect = () => invoke<SimpleFINStatus>('simplefin_disconnect');

export const simplefinReviewItems = () => invoke<SimpleFINReviewItem[]>('simplefin_review_items');

/** Import a held row after all, or leave it out for good. Answers what is still waiting. */
export const simplefinResolveReview = (id: string, importIt: boolean) =>
  invoke<SimpleFINReviewItem[]>('simplefin_resolve_review', { id, import: importIt });

// ---------------------------------------------------------------------------
// Multi-user: edit holds, the news beat, people and machines.
// ---------------------------------------------------------------------------

export const leaseAcquire = (kind: string, recordId: string) =>
  invoke<{ held: boolean }>('lease_acquire', { kind, recordId });

export const leaseRenew = (kind: string, recordId: string) =>
  invoke<{ held: boolean }>('lease_renew', { kind, recordId });

export const leaseRelease = (kind: string, recordId: string) =>
  invoke<{ held: boolean }>('lease_release', { kind, recordId });

export const leaseHolders = (kind: string) =>
  invoke<{ recordId: string; holder: string }[]>('lease_holders', { kind });

export const newsCatchUp = (mark: { run: string; seq: number } | null) =>
  invoke<
    | { status: 'notices'; notices: any[]; mark: { run: string; seq: number } }
    | { status: 'start_over'; mark: { run: string; seq: number } }
  >('news_catch_up', { mark });

/** A person as the People screen shows them. Never carries a password hash. */
export interface Person {
  id: string;
  login: string;
  display_name: string;
  is_owner: boolean;
  is_active: boolean;
  created_at: string;
  updated_at: string;
  row_version: number;
  /** Area -> 'read' | 'write'. An area left out means no access. */
  grants: Record<string, AccessLevel>;
}

export type AccessLevel = 'none' | 'read' | 'write';

export const listUsers = () => invoke<Person[]>('list_users');

export const createPerson = (request: {
  login: string;
  displayName: string;
  password: string;
  isOwner: boolean;
  grants: Record<string, AccessLevel>;
}) => invoke<Person>('create_user', request);

export const setUserGrants = (
  userId: string,
  grants: Record<string, AccessLevel>,
  isOwner?: boolean
) => invoke<{ updated: boolean }>('set_user_grants', { userId, grants, isOwner: isOwner ?? null });

export const setUserActive = (userId: string, isActive: boolean) =>
  invoke<{ updated: boolean }>('set_user_active', { userId, isActive });

export const changeUserPassword = (userId: string, newPassword: string) =>
  invoke<{ updated: boolean }>('change_user_password', { userId, newPassword });

export const deleteUser = (userId: string) =>
  invoke<{ deleted: boolean }>('delete_user', { userId });

export const changeOwnPassword = (currentPassword: string, newPassword: string) =>
  invoke<{ updated: boolean }>('change_own_password', { currentPassword, newPassword });

export const listDevices = () => invoke<any[]>('list_devices');

export const revokeDevice = (deviceId: string) =>
  invoke<{ revoked: boolean }>('revoke_device', { deviceId });

export const maintenanceStatus = () =>
  invoke<{ closed_by: string; closed_by_id: string; closed_at: string } | null>(
    'maintenance_status'
  );

export const maintenanceClose = () => invoke<any>('maintenance_close');
export const maintenanceReopen = () => invoke<{ closed: boolean }>('maintenance_reopen');
