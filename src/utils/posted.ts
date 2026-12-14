/**
 * The posted-amount rule, for totals worked out in the window.
 *
 * Mirrors the rule in the Rust models (`models::transaction`), which the host
 * applies to balances, budgets and reports: a transaction counts when it is
 * not a split parent and is not void. A split parent's money is carried by
 * its parts, so counting both would count it twice; a void transaction is
 * kept for the record but moved no money. Transfers move balances but are
 * neither income nor expense.
 *
 * Prefer figures the host has already totalled. This is for screens that
 * total a list they hold anyway.
 */
import Decimal from 'decimal.js';
import { parseMoney } from './money';
import type { Transaction } from '../types';

type Countable = Pick<Transaction, 'is_split' | 'status'>;

/** Whether a transaction counts towards any total. */
export function isPosted(tx: Countable): boolean {
  return !tx.is_split && tx.status !== 'void';
}

export interface Totals {
  income: Decimal;
  expenses: Decimal;
  net: Decimal;
}

/** Income, expenses and net of the transactions that count. */
export function postedTotals(
  transactions: Pick<Transaction, 'is_split' | 'status' | 'transaction_type' | 'amount'>[]
): Totals {
  let income = new Decimal(0);
  let expenses = new Decimal(0);
  for (const tx of transactions) {
    if (!isPosted(tx)) continue;
    if (tx.transaction_type === 'income') income = income.plus(parseMoney(tx.amount));
    else if (tx.transaction_type === 'expense') expenses = expenses.plus(parseMoney(tx.amount));
  }
  return { income, expenses, net: income.minus(expenses) };
}

/**
 * How a transaction moves its own account's balance, ignoring its status —
 * for screens such as reconciliation that decide by status themselves. Zero
 * for a split parent, whose parts carry its money, and for a transfer whose
 * direction is not known.
 */
export function signedAmount(
  tx: Pick<Transaction, 'is_split' | 'transaction_type' | 'amount' | 'transfer_direction'>
): Decimal {
  if (tx.is_split) return new Decimal(0);
  const amount = parseMoney(tx.amount);
  switch (tx.transaction_type) {
    case 'income':
      return amount;
    case 'expense':
      return amount.negated();
    case 'transfer':
      if (tx.transfer_direction === 'in') return amount;
      if (tx.transfer_direction === 'out') return amount.negated();
      return new Decimal(0);
    default:
      return new Decimal(0);
  }
}
