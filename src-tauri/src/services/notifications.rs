use chrono::{NaiveDate, Utc};
use serde::{Deserialize, Serialize};

use crate::models::{RecurringTransaction, TransactionType};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BillReminder {
    pub recurring_id: String,
    pub description: String,
    pub amount: String,
    pub due_date: NaiveDate,
    pub days_until: i64,
    pub transaction_type: TransactionType,
    pub account_name: String,
    pub category_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationSettings {
    pub enabled: bool,
    pub days_before: i32,
    pub show_amount: bool,
    pub sound: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            days_before: 3,
            show_amount: true,
            sound: true,
        }
    }
}

pub fn get_bill_reminders(
    recurring: &[RecurringTransaction],
    accounts: &std::collections::HashMap<String, String>,
    categories: &std::collections::HashMap<String, String>,
    days_ahead: i32,
) -> Vec<BillReminder> {
    let today = Utc::now().date_naive();
    let end_date = today + chrono::Duration::days(days_ahead as i64);

    let mut reminders: Vec<BillReminder> = recurring
        .iter()
        .filter(|r| {
            r.is_active
                && r.next_occurrence >= today
                && r.next_occurrence <= end_date
                && r.reminder_days.is_some()
        })
        .map(|r| {
            let days_until = (r.next_occurrence - today).num_days();
            let account_name = accounts.get(&r.account_id).cloned().unwrap_or_default();
            let category_name = r
                .category_id
                .as_ref()
                .and_then(|id| categories.get(id).cloned());

            BillReminder {
                recurring_id: r.id.clone(),
                description: r.description.clone(),
                amount: r.amount.to_string(),
                due_date: r.next_occurrence,
                days_until,
                transaction_type: r.transaction_type.clone(),
                account_name,
                category_name,
            }
        })
        .collect();

    reminders.sort_by_key(|r| r.due_date);
    reminders
}

pub fn format_notification_title(reminder: &BillReminder) -> String {
    if reminder.days_until == 0 {
        format!("{} Due Today", reminder.description)
    } else if reminder.days_until == 1 {
        format!("{} Due Tomorrow", reminder.description)
    } else {
        format!(
            "{} Due in {} Days",
            reminder.description, reminder.days_until
        )
    }
}

pub fn format_notification_body(reminder: &BillReminder, show_amount: bool) -> String {
    let type_str = match reminder.transaction_type {
        TransactionType::Expense => "Payment",
        TransactionType::Income => "Income",
        TransactionType::Transfer => "Transfer",
    };

    if show_amount {
        format!(
            "{}: ${} - {}",
            type_str,
            reminder.amount,
            reminder.due_date.format("%B %d, %Y")
        )
    } else {
        format!(
            "{} due on {}",
            type_str,
            reminder.due_date.format("%B %d, %Y")
        )
    }
}

/// The setting listing which bills have been announced for which due date.
const ANNOUNCED_KEY: &str = "bill_reminders_announced";

/// A bill and the due date it was announced for. A later due date of the same
/// bill is a new reminder.
fn announcement_key(reminder: &BillReminder) -> String {
    format!("{}|{}", reminder.recurring_id, reminder.due_date)
}

/// The reminders inside the window that have not yet been announced.
pub fn to_announce<'a>(
    reminders: &'a [BillReminder],
    days_before: i32,
    already: &std::collections::HashSet<String>,
) -> Vec<&'a BillReminder> {
    reminders
        .iter()
        .filter(|r| r.days_until <= days_before as i64)
        .filter(|r| !already.contains(&announcement_key(r)))
        .collect()
}

pub fn announced(
    conn: &rusqlite::Connection,
) -> crate::database::DbResult<std::collections::HashSet<String>> {
    Ok(crate::database::repository::get_setting(conn, ANNOUNCED_KEY)?
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .unwrap_or_default()
        .into_iter()
        .collect())
}

/// Remember these as announced. Entries for due dates already past are
/// dropped on the way, so the list stays as short as the reminder window.
pub fn record_announced(
    conn: &rusqlite::Connection,
    shown: &[&BillReminder],
    today: NaiveDate,
) -> crate::database::DbResult<()> {
    let mut keys: Vec<String> = announced(conn)?
        .into_iter()
        .filter(|key| {
            key.rsplit('|')
                .next()
                .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
                .is_some_and(|due| due >= today)
        })
        .collect();
    for reminder in shown {
        let key = announcement_key(reminder);
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys.sort();
    let raw = serde_json::to_string(&keys)
        .map_err(|e| crate::database::DatabaseError::Other(e.to_string()))?;
    crate::database::repository::set_setting(conn, ANNOUNCED_KEY, &raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;

    fn reminder(id: &str, due: NaiveDate, days_until: i64) -> BillReminder {
        BillReminder {
            recurring_id: id.to_string(),
            description: format!("Bill {id}"),
            amount: "10.00".to_string(),
            due_date: due,
            days_until,
            transaction_type: TransactionType::Expense,
            account_name: "Checking".to_string(),
            category_name: None,
        }
    }

    #[test]
    fn a_bill_is_announced_once_per_due_date() {
        let db = Database::in_memory().unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let due = today + chrono::Duration::days(2);
        let rent = [reminder("rent", due, 2)];

        let first = db.with_connection(announced).unwrap();
        let shown = to_announce(&rent, 3, &first);
        assert_eq!(shown.len(), 1);
        db.with_connection(|c| record_announced(c, &shown, today)).unwrap();

        let second = db.with_connection(announced).unwrap();
        assert!(to_announce(&rent, 3, &second).is_empty(), "the same due date must not repeat");

        // Next month's rent is a new reminder.
        let next = [reminder("rent", due + chrono::Duration::days(30), 2)];
        assert_eq!(to_announce(&next, 3, &second).len(), 1);
    }

    #[test]
    fn past_due_dates_are_forgotten() {
        let db = Database::in_memory().unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let old = reminder("gym", today - chrono::Duration::days(5), 0);
        db.with_connection(|c| record_announced(c, &[&old], today - chrono::Duration::days(5)))
            .unwrap();
        let fresh = reminder("rent", today, 0);
        db.with_connection(|c| record_announced(c, &[&fresh], today)).unwrap();
        let kept = db.with_connection(announced).unwrap();
        assert_eq!(kept.len(), 1);
        assert!(kept.contains(&announcement_key(&fresh)));
    }

    #[test]
    fn bills_outside_the_window_wait() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let later = [reminder("car", today + chrono::Duration::days(6), 6)];
        assert!(to_announce(&later, 3, &Default::default()).is_empty());
    }
}
