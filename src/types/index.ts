export type AccountType = 'checking' | 'savings' | 'credit_card' | 'cash' | 'investment' | 'loan' | 'other';
export type TransactionType = 'income' | 'expense' | 'transfer';
export type TransactionStatus = 'pending' | 'cleared' | 'reconciled' | 'void';
export type CategoryType = 'income' | 'expense';
export type BudgetPeriod = 'weekly' | 'biweekly' | 'monthly' | 'quarterly' | 'yearly';
export type RecurrenceFrequency = 'daily' | 'weekly' | 'biweekly' | 'monthly' | 'quarterly' | 'yearly';
export type GoalType = 'savings' | 'debt_payoff' | 'purchase' | 'emergency' | 'custom';
export type GoalStatus = 'active' | 'completed' | 'paused' | 'cancelled';

export interface Account {
  id: string;
  name: string;
  account_type: AccountType;
  balance: string;
  currency: string;
  institution?: string;
  account_number_last4?: string;
  is_active: boolean;
  created_at: string;
  updated_at: string;
  /**
   * Which version of the row this is. Sent back with a save so a change
   * someone else made in the meantime is refused rather than overwritten.
   */
  row_version: number;
}

export interface CreateAccountRequest {
  name: string;
  account_type: AccountType;
  balance?: string;
  currency?: string;
  institution?: string;
  account_number_last4?: string;
}

export interface Transaction {
  id: string;
  account_id: string;
  transaction_type: TransactionType;
  amount: string;
  date: string;
  description: string;
  category_id?: string;
  payee?: string;
  notes?: string;
  status: TransactionStatus;
  is_split: boolean;
  parent_transaction_id?: string;
  recurring_id?: string;
  transfer_account_id?: string;
  imported_id?: string;
  /** The bank's own ID for a row imported by bank sync. */
  provider_transaction_id?: string | null;
  created_at: string;
  updated_at: string;
  /**
   * Which version of the row this is. Sent back with a save so a change
   * someone else made in the meantime is refused rather than overwritten.
   */
  row_version: number;
  /** Each side of a transfer: whether money leaves this account or arrives. */
  transfer_direction?: TransferDirection | null;
}

export type TransferDirection = 'out' | 'in';

export interface CreateTransactionRequest {
  account_id: string;
  transaction_type: TransactionType;
  amount: string;
  date: string;
  description: string;
  category_id?: string;
  payee?: string;
  notes?: string;
  status?: TransactionStatus;
  transfer_account_id?: string;
  parent_transaction_id?: string;
}

export interface TransactionFilter {
  account_ids?: string[];
  category_ids?: string[];
  transaction_types?: TransactionType[];
  start_date?: string;
  end_date?: string;
  min_amount?: string;
  max_amount?: string;
  search_text?: string;
  status?: TransactionStatus[];
  /** Only rows with no category. */
  uncategorized?: boolean;
  /** Let `search_text` match notes as well as description and payee. */
  search_notes?: boolean;
}

/** Income, expenses and net under the posted rule, as decimal strings. */
export interface PostedTotals {
  income: string;
  expenses: string;
  net: string;
}

/** One page of the Transactions list; the counts and totals cover every match. */
export interface TransactionPage {
  rows: Transaction[];
  total_count: number;
  uncategorized_count: number;
  totals: PostedTotals;
  offset: number;
  limit: number;
}

/** Matches `MAX_PAGE_ROWS` in the Rust models: the host never sends more. */
export const MAX_PAGE_ROWS = 500;

export interface SplitResult {
  parent: Transaction;
  parts: Transaction[];
}

export interface CreateTransferRequest {
  from_account_id: string;
  to_account_id: string;
  amount: string;
  date: string;
  description?: string;
  notes?: string;
}

export interface TransferResult {
  from_transaction_id: string;
  to_transaction_id: string;
  transfer_pair_id: string;
}

export interface Category {
  id: string;
  name: string;
  category_type: CategoryType;
  color: string;
  icon?: string;
  parent_id?: string;
  is_system: boolean;
  is_active: boolean;
  created_at: string;
  updated_at: string;
  /**
   * Which version of the row this is. Sent back with a save so a change
   * someone else made in the meantime is refused rather than overwritten.
   */
  row_version: number;
}

export interface CreateCategoryRequest {
  name: string;
  category_type: CategoryType;
  color: string;
  icon?: string;
  parent_id?: string;
}

export interface Budget {
  id: string;
  name: string;
  category_id: string;
  amount: string;
  period: BudgetPeriod;
  start_date: string;
  end_date?: string;
  rollover: boolean;
  is_active: boolean;
  created_at: string;
  updated_at: string;
  /**
   * Which version of the row this is. Sent back with a save so a change
   * someone else made in the meantime is refused rather than overwritten.
   */
  row_version: number;
}

export interface CreateBudgetRequest {
  name: string;
  category_id: string;
  amount: string;
  period: BudgetPeriod;
  start_date: string;
  end_date?: string;
  rollover?: boolean;
}

export interface BudgetStatus {
  budget: Budget;
  category_name: string;
  category_color: string;
  spent: string;
  remaining: string;
  percentage_used: number;
  period_start: string;
  period_end: string;
  is_over_budget: boolean;
  /** Unspent money brought forward from earlier periods, when rollover is on. */
  rolled_over?: string;
}

export interface RecurringTransaction {
  id: string;
  account_id: string;
  transaction_type: TransactionType;
  amount: string;
  description: string;
  category_id?: string;
  payee?: string;
  frequency: RecurrenceFrequency;
  start_date: string;
  end_date?: string;
  next_occurrence: string;
  day_of_month?: number;
  day_of_week?: number;
  auto_post: boolean;
  reminder_days?: number;
  is_active: boolean;
  created_at: string;
  updated_at: string;
  /**
   * Which version of the row this is. Sent back with a save so a change
   * someone else made in the meantime is refused rather than overwritten.
   */
  row_version: number;
}

/**
 * An edit to a scheduled transaction. Fields left out are left as they were;
 * `null` clears an optional one.
 */
export interface UpdateRecurringRequest {
  id: string;
  account_id?: string;
  transaction_type?: TransactionType;
  amount?: string;
  description?: string;
  category_id?: string | null;
  payee?: string | null;
  frequency?: RecurrenceFrequency;
  next_occurrence?: string;
  end_date?: string | null;
  day_of_month?: number | null;
  auto_post?: boolean;
  reminder_days?: number | null;
  is_active?: boolean;
}

export interface CreateRecurringRequest {
  account_id: string;
  transaction_type: TransactionType;
  amount: string;
  description: string;
  category_id?: string;
  payee?: string;
  frequency: RecurrenceFrequency;
  start_date: string;
  end_date?: string;
  day_of_month?: number;
  auto_post?: boolean;
  reminder_days?: number;
}

export interface UpcomingRecurring {
  recurring: RecurringTransaction;
  next_date: string;
  days_until: number;
  category_name?: string;
  account_name: string;
}

export interface SavingsGoal {
  id: string;
  name: string;
  goal_type: GoalType;
  target_amount: string;
  current_amount: string;
  target_date?: string;
  account_id?: string;
  color: string;
  icon?: string;
  notes?: string;
  status: GoalStatus;
  created_at: string;
  updated_at: string;
  /**
   * Which version of the row this is. Sent back with a save so a change
   * someone else made in the meantime is refused rather than overwritten.
   */
  row_version: number;
}

export interface CreateGoalRequest {
  name: string;
  goal_type: GoalType;
  target_amount: string;
  current_amount?: string;
  target_date?: string;
  account_id?: string;
  color?: string;
  icon?: string;
  notes?: string;
}

export interface CalendarEvent {
  id: string;
  title: string;
  date: string;
  amount: string;
  transaction_type: TransactionType;
  category_name?: string;
  category_color?: string;
  is_recurring: boolean;
  account_name: string;
  /** On a scheduled entry not yet posted: the recurring transaction it comes from. */
  recurring_id?: string;
}

export interface ImportMapping {
  date_column: string;
  description_column: string;
  amount_column: string;
  debit_column?: string;
  credit_column?: string;
  category_column?: string;
  date_format: string;
  has_header: boolean;
  skip_rows: number;
}

export interface RawTransaction {
  date: string;
  description: string;
  amount: string;
  debit?: string;
  credit?: string;
  category?: string;
}

export interface ImportResult {
  imported: Transaction[];
  skipped_duplicates: number;
  errors: string[];
}

export interface SpendingByCategory {
  category_id: string;
  category_name: string;
  category_color: string;
  total: string;
  percentage: number;
  transaction_count: number;
}

export interface MonthlyTrend {
  month: string;
  year: number;
  income: string;
  expenses: string;
  net: string;
}

export interface DailyBalance {
  date: string;
  balance: string;
  income: string;
  expenses: string;
}

export interface CashFlowReport {
  period_start: string;
  period_end: string;
  total_income: string;
  total_expenses: string;
  net_cash_flow: string;
  income_by_category: SpendingByCategory[];
  expenses_by_category: SpendingByCategory[];
  daily_balances: DailyBalance[];
}

export interface CategoryRule {
  id: string;
  category_id: string;
  pattern: string;
  field: string;
  is_regex: boolean;
  priority: number;
  created_at: string;
}

export interface BillReminder {
  recurring_id: string;
  description: string;
  amount: string;
  due_date: string;
  days_until: number;
  transaction_type: TransactionType;
  account_name: string;
  category_name?: string;
}

export interface NotificationSettings {
  enabled: boolean;
  days_before: number;
  show_amount: boolean;
  sound: boolean;
}

export interface EncryptionStatus {
  /** The budget needs a password to open. */
  enabled: boolean;
  /** The budget is open. */
  unlocked: boolean;
  /**
   * Encryption was turned on in a version that never actually encrypted the
   * file; it is encrypted when next unlocked.
   */
  needs_upgrade: boolean;
}

export interface BackupMetadata {
  version: string;
  created_at: string;
  app_version: string;
  account_count: number;
  transaction_count: number;
  category_count: number;
  // Counted from backup format 2.0; zero when read from a 1.0 file.
  budget_count: number;
  recurring_count: number;
  goal_count: number;
  goal_contribution_count: number;
  category_rule_count: number;
  cancelled_subscription_count: number;
  /** Sentences naming what the backup deliberately leaves out, and why. */
  excluded: string[];
}

/** What a backup file is, read before any password is asked for. */
export interface BackupFileInfo {
  encrypted: boolean;
  created_at: string | null;
  /** Absent for a password-protected file, which keeps even its counts inside the encryption. */
  metadata: BackupMetadata | null;
}

/**
 * `empty`: the budget had no records of its own, so the result is an exact copy.
 * `merge`: the budget already had data, so only records it lacked are added.
 */
export type RestoreMode = 'empty' | 'merge';

export interface RestoreCounts {
  kind: string;
  label: string;
  /** The label for exactly one record ("account"). */
  singular: string;
  in_backup: number;
  /** Not in the budget before; added with the backup's id. */
  added: number;
  /** Already in the budget and identical; skipped. */
  already_present: number;
  /** Already in the budget but changed since the backup; the budget's copy was kept. */
  kept_existing: number;
  /** Built-in categories replaced with the backup's copy (empty mode only). */
  replaced: number;
}

/** What a restore did, or for a preview (`dry_run`) would do. */
export interface RestoreReport {
  mode: RestoreMode;
  dry_run: boolean;
  backup: BackupMetadata;
  kinds: RestoreCounts[];
}

export interface DetectedRecurring {
  description: string;
  payee?: string;
  frequency: RecurrenceFrequency;
  average_amount: string;
  amount_is_consistent: boolean;
  transaction_type: TransactionType;
  occurrence_count: number;
  occurrence_dates: string[];
  typical_day_of_month?: number;
  confidence: number;
  account_id: string;
  category_id?: string;
  suggested_category_id?: string;
}

export interface CancelledSubscription {
  id: string;
  recurring_id: string;
  description: string;
  amount: string;
  frequency: RecurrenceFrequency;
  cancelled_at: string;
  reason?: string;
  estimated_yearly_savings: string;
  created_at: string;
}

export interface SavingsSummary {
  total_yearly_savings: string;
  total_monthly_savings: string;
  cancelled_count: number;
  cancelled_subscriptions: CancelledSubscription[];
}

export interface AutoCategorizeResult {
  total_categorized: number;
  breakdown: CategoryBreakdown[];
}

export interface CategoryBreakdown {
  category_id: string;
  category_name: string;
  count: number;
}

export interface BatchCategorizeResult {
  total_updated: number;
  keyword: string;
  rule_saved: boolean;
}

export interface UserCategoryRule {
  id: string;
  pattern: string;
  category_id: string;
  category_name: string;
  created_at: string;
}

export interface SplitPart {
  amount: string;
  category_id?: string;
  description?: string;
}

export interface CreateSplitTransactionRequest {
  parent_transaction_id: string;
  parts: SplitPart[];
}

// SimpleFIN Integration Types
//
// The access URL is a credential and stays in Rust; nothing here carries it.

export type SimpleFINSyncInterval = 'manual' | 'daily' | 'weekly';

export interface SimpleFINAccountMapping {
  simplefinAccountId: string;
  simplefinAccountName: string;
  simplefinInstitution: string;
  indibudgetAccountId: string | null; // null = not mapped / skip
}

export interface SimpleFINStatus {
  connected: boolean;
  /** Where the access URL is kept: the OS keychain, or this budget's database when there is none. */
  credentialStorage: 'keychain' | 'database' | null;
  lastSync: string | null;
  /** The last sync's failure, until a sync succeeds. */
  lastError: string | null;
  autoSync: boolean;
  syncInterval: SimpleFINSyncInterval;
  accountMappings: SimpleFINAccountMapping[];
  pendingReviews: number;
}

export interface SimpleFINAccount {
  id: string;
  name: string;
  institution: string;
  currency: string;
  balance: string;
}

/** A synced row held back because it looks like one already in the budget. */
export interface SimpleFINReviewItem {
  id: string;
  account_id: string;
  transaction_type: TransactionType;
  amount: string;
  date: string;
  description: string;
  payee: string | null;
  has_provider_id: boolean;
  matched_transaction_id: string | null;
  matched_description: string | null;
}

export interface SimpleFINSyncReport {
  /** An automatic sync that was not due, or found another sync running. */
  skipped: boolean;
  accountsFound: number;
  imported: number;
  skippedDuplicates: number;
  skippedPending: number;
  needsReview: SimpleFINReviewItem[];
  errors: string[];
}

/** One payee's totals, from `get_payee_summaries`. */
export interface PayeeSummary {
  /** As most recently written. */
  name: string;
  transaction_count: number;
  /** Expenses only, as a decimal string. */
  total_spent: string;
  last_date: string;
  category_ids: string[];
}
