# indiBudget — Feature List

**indiBudget** is a privacy-focused, local-first personal finance desktop application. All your financial data lives in a SQLite database on your own hardware — no cloud account, no tracking, no subscription required. Use it on one computer, or share one budget across several on your home network. Built with a Rust (Tauri) backend and Vue 3 frontend for native performance and a modern interface.

---

## Accounts & Net Worth
- **Seven account types:** Checking, Savings, Credit Card, Cash, Investment, Loan, and Other
- Track opening balance, currency, institution, and masked account number (`****1234`)
- **Always-accurate balances** derived from your transaction history
- **Net Worth tracking** that correctly treats credit cards and loans as liabilities
- **Multi-currency support** with 12 currencies (USD, EUR, GBP, JPY, CAD, AUD, CHF, CNY, INR, MXN, BRL, KRW)
- **Account-to-account transfers** with linked transactions that stay in sync
- **Statement reconciliation** to match your records against bank statements

## Transactions
- Income, expense, and transfer types with category, payee, notes, and status
- **Four-state workflow:** Pending → Cleared → Reconciled, plus Void
- **Powerful filtering:** full-text search, by account, category, type, or date range (with presets)
- **Split transactions** — divide a single transaction across multiple categories
- Live summary stats (income, expenses, net) on any filtered view
- **CSV export** of any transaction set

## Budgeting
- **Five budget periods:** Weekly, Bi-weekly, Monthly, Quarterly, Yearly
- Visual progress bars with over-budget warnings
- Optional **rollover** of unused budget to the next period
- Full **create, edit, and delete** for every budget
- **Budget templates:** 50/30/20 Rule, Zero-Based, Minimalist, and Family Budget — with live preview

## Smart Categorization
- **35+ built-in categories**, fully color-coded, plus unlimited custom categories
- **Subcategories** — organize categories into parent/child groups
- **Intelligent auto-categorization engine** recognizing hundreds of real-world merchants
- **Priority-based matching** with support for text and regex rules
- **Auto-categorize on import** and one-click categorization of existing transactions
- **Batch categorize by keyword** with the option to save reusable rules

## Recurring Transactions & Subscription Management
- Track recurring bills and income across six frequencies
- **Edit any scheduled transaction in place** — amount, account, category, frequency, next due date or end date — from the Recurring page or straight from the calendar
- **Automatic pattern detection** that finds recurring charges in your history with a **confidence score**
- **Subscription cancellation tracking** that calculates your **estimated yearly savings**
- Savings dashboard showing total monthly and annual savings from cancelled subscriptions

## Savings Goals
- **Five goal types:** Savings, Debt Payoff, Purchase, Emergency Fund, Custom
- Progress tracking with target dates and contribution quick-fills
- **Monthly-needed calculator** to stay on pace for time-based goals

## Bill Calendar
- Full month and list calendar views
- Two modes: actual **Transactions** and **Upcoming Bills**
- Daily summaries of bills and deposits, plus monthly expected-income/expense cards
- 30-day upcoming-bills sidebar

## Reports & Analytics
- **Net Worth** summary with 7-day and 30-day change tracking
- **Net Worth History** chart with daily snapshots
- **Cash Flow** analysis with income/expense breakdowns and running balances
- **Spending by Category** doughnut chart
- **Income vs. Expenses** and **Monthly Trends** charts
- **Savings Rate analytics** with best/worst months and a 20%-target indicator
- Year-over-year comparison
- **Export to PDF and CSV**

## Import / Export
- **Five import formats:** CSV, Excel (.xlsx/.xls), OFX, QFX, and QIF (Quicken)
- Automatic format detection and guided column mapping
- **Smart duplicate detection** — re-import the same file safely without creating duplicates
- Auto-categorization of imported transactions
- Import history log

## Bank Sync (SimpleFIN)
- Optional integration with **SimpleFIN**, a privacy-focused bank aggregator
- **Your bank credentials never touch indiBudget**, and the SimpleFIN access link is kept in your operating system's keychain; requests are made by the app itself, never by the window
- **Duplicates recognised by the bank's own transaction ID**, so a repeated sync imports nothing twice and two identical purchases are both kept; look-alikes of transactions you entered yourself are held for you to review
- Map bank accounts to indiBudget accounts, sync on demand or automatically (daily/weekly)
- Duplicate-aware imports with progress reporting

## Sharing a Budget Across Computers
- **One budget, several people** — a couple or a family can all work from the same budget from their own computers
- One computer **hosts** and the others connect to it over your home network; no cloud service is involved at any point
- **Finds the host for you** — computers hosting a budget on your network are listed by name, so nobody has to type an address
- **Pairing with a short code** read off the host's screen, plus an identity code you can compare aloud to be sure you reached the right computer; the pairing key is kept in your operating system's keychain
- **Per-person accounts** with their own login and password, secured with Argon2id
- **Five permission areas** — Money, Planning, Structure, Reports and Admin — so a partner can have full access while a teenager tracks their own goals without seeing the mortgage
- **Live updates** — the host tells the other computers the moment something changes, so it appears on theirs almost at once
- **Edit protection** — open a budget someone else is editing and it says so, by name, before you start typing rather than after
- Two people can log the evening's receipts at the same time without ever waiting on each other
- A save built on something that changed since you opened it is refused with your typing kept, never quietly overwritten
- **Maintenance mode** — pause everyone's changes while you take a backup; people can still look at the budget, and any administrator can reopen it
- **See who is connected** — by person and computer, while you host
- **Manage paired computers** — revoke a lost or stolen machine without changing anyone's password
- **Deactivate someone who has left** without un-pairing the computers they used

## Security & Privacy
- **Local-first** — your data lives on hardware you own. There is no cloud account, no server of ours, and nothing is ever sent to us or to any third party.
- With sharing switched off, which is the default, your data never leaves the computer it is on
- With sharing switched on, it travels only between your own computers, over your own network, encrypted with TLS — still never to a cloud service
- Optional **encryption of the whole budget file** and its journal with SQLCipher (AES-256, every page authenticated), opening on an unlock screen; turning it on or off rewrites the file safely
- **Argon2id key derivation** (64 MB / 3 iterations / 256-bit) — resistant to brute-force attacks; the password is never stored
- **Lock** closes the budget and clears it from the window
- Password strength enforcement, lock/unlock, and password change
- **Path-traversal protection** on all file operations

## Backup & Restore
- **Complete backups**, including closed and inactive records, split purchases, goal contributions and cancelled subscriptions
- **Password-protected backups** with AES-256-GCM; unprotected backups are clearly labelled as readable by anyone with the file
- **All-or-nothing restore** with a preview first: an exact copy into an empty budget, or only what is missing into one with data, and real counts afterwards
- **Backup reminders** to keep your data protected

## Notifications
- **Native OS notifications** for upcoming bills
- Configurable reminder window with adaptive messaging ("Due Today," "Due Tomorrow," etc.)

## General
- **Light, Dark, and System themes**
- Configurable currency and date formats
- Dashboard with at-a-glance stats, alerts, and quick insights
- **Payee analytics** — see spending patterns by merchant
- Open source (MIT license)

---

### Technical Highlights
- **Local-first architecture** — on-device SQLite, no cloud dependency
- **Native desktop performance** via Rust + Tauri (small binary, low memory footprint)
- **Real encryption at rest** — SQLCipher (AES-256) for the budget file, AES-256-GCM for backups, keys from Argon2id
- **Five-format import engine** with idempotent duplicate detection
- **LAN sharing over TLS** with certificate pinning rather than a certificate authority, because a computer on a home network has no name a CA could vouch for
- **Cross-platform:** Linux (AppImage, .deb, .rpm), with Windows and macOS support via Tauri
