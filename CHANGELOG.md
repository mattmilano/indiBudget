# Changelog

All notable changes to indiBudget are recorded here.

This project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html), and
the format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [1.1.0] — 2026-09-21

The first release to be announced. Version 1.0.0 was released quietly, without
an announcement; the changes below are what 1.1.0 adds to it.

### Added

**Sharing a budget across computers.** A couple or a family can work from one
budget, each from their own computer. One machine hosts and the others connect
across the home network — no cloud service is involved at any point.

- Pairing with a short code read off the host's screen, plus an identity code
  that can be compared aloud to confirm you reached the right computer
- Per-person logins secured with Argon2id
- A People screen for adding household members, choosing what each can reach
  (with ready-made presets), resetting passwords, and deactivating or removing
  someone. Anyone can change their own password
- Five permission areas — Money, Planning, Structure, Reports and Admin — each
  settable to no access, read, or read and write
- Finding the host on your network automatically, rather than typing its
  address (typing it still works where the network does not pass the
  announcements on)
- A list of who is connected right now, by person and computer, and a slim
  blue bar across the top of the window naming the host (when joined) or
  whoever is connected (when hosting), with a button to disconnect
- Live updates: the host tells every connected computer the moment something
  changes, so it appears on the others almost at once. A five-second check
  runs underneath in case that message is lost
- Edit protection on budgets, accounts, categories and goals: opening one
  someone else is editing says so by name, before the typing rather than after
  the save. Transactions deliberately take no hold, so two people can log the
  evening's receipts at once without waiting on each other. Underneath, a save
  built on a record that changed since it was opened is refused, with what
  you typed kept in place
- Maintenance mode, pausing everyone's changes while a backup is taken. Reading
  keeps working, and any administrator can reopen it
- Paired-computer management, including revoking a lost or stolen machine
  without changing anyone's password
- Deactivating someone who has left, without un-pairing the computers they used

**Other features**

- Editing scheduled (recurring) transactions in place — description, amount,
  expense or income, account, category, payee, frequency, next due date and
  end date — from the Recurring page or straight from the calendar, rather
  than deleting and recreating them
- An MIT `LICENSE` file, and a user agreement that covers only the distributed
  application, not the source code
- **Real encryption of the budget file** with SQLCipher (AES-256, every page
  authenticated), covering the database and its journal, with the key derived
  from your password by Argon2id. An encrypted budget opens on an unlock
  screen; Lock Now closes it and clears it from the window. Turning
  encryption on or off rewrites the file safely and survives interruption
- **Password-protected backups**, encrypted with AES-256-GCM
- **A restore preview** saying whether a backup will make an exact copy or add
  only what is missing, with real counts, before anything changes
- **SimpleFIN review**: a bank transaction that looks like one you entered
  yourself is held for you to import or skip, and your choice is remembered

### Changed

- Backups now include closed and inactive records, goal contributions,
  cancelled subscriptions and whether each rule was yours, and deliberately
  leave out settings, people, paired computers, the SimpleFIN connection and
  the encryption setup. The backup format is 2.0; 1.0 files still restore
- A restore is all or nothing: if any record in the file does not fit,
  nothing is restored and the record is named
- SimpleFIN connects with a setup token, and the access link it gives is kept
  in the operating system's keychain. Requests are made by the app itself
- The Transactions list loads a page at a time, with totals for everything
  matching, and the Payees screen gets its totals already added up, so very
  large budgets load — including over sharing, where a full list could exceed
  the size limit for one message
- Every screen showing budget data refreshes when another computer changes
  something, without disturbing a form being filled in
- Editing one side of a transfer now updates the other side too, and changing
  a split purchase's account, date or status changes its parts with it
- PDF export loads its library only when used, so the Reports screen opens
  faster
- Building indiBudget now needs Perl (Strawberry Perl on Windows), because the
  OpenSSL used by SQLCipher is compiled from source
- A dismissable warning when the database is on a network drive or inside a
  folder a sync service (Dropbox, OneDrive, iCloud Drive and others) keeps in
  step, where it could be corrupted. `INDIBUDGET_DATA_DIR` points indiBudget
  at a local folder instead
- Only one window can have the budget open at a time, so two windows never
  keep separate ideas of who is editing what
- The database file is brought fully up to date after every change, so a copy
  taken by hand is always complete
- Moved to Tailwind CSS 4. Screens look the same apart from a slightly more
  vivid colour palette, most noticeably in reds
- Privacy wording throughout now describes what sharing actually does: your data
  stays on hardware you own and reaches no third party, but it does travel
  between your own computers when sharing is switched on

### Fixed

- Saving an account edit no longer moves its balance: the balance box showed
  the current balance but saved it as the opening balance, counting every
  transaction a second time
- Recording a goal contribution added it in place of the amount already saved,
  rather than on top of it
- Dates such as "Next Due" showed the day before in time zones west of
  Greenwich, including all of the Americas
- A monthly bill set up on the 29th, 30th or 31st no longer drifts to an
  earlier day after a short month
- Restoring a backup could double a balance: an account with a $0 opening
  balance was given its current balance as the opening balance, and then had
  its transactions added again
- Restoring could fail part-way, leaving some records added, while reporting
  the backup file's counts as if everything had worked. Transactions in closed
  accounts, and split parts listed before their purchase, did not restore
- Reports and the Transactions totals counted a split purchase twice, as the
  whole and as its parts; balances counted voided transactions. One rule now
  decides what counts everywhere
- Cash flow started from today's balance rather than the balance at the start
  of the period, and its income breakdown showed expenses
- A transfer or a split could be left half-saved if something failed partway,
  and transfers decided their direction by reading their description, so
  editing it could change both balances. Each is now saved in one step, and a
  transfer's direction is stored
- Two people saving the same record at the same moment could both succeed,
  one silently overwriting the other
- SimpleFIN folded two identical purchases on the same day into one
- Budget rollover was shown as an option but never carried anything over
- Automatic SimpleFIN sync and bill reminders were saved in Settings but never
  ran
- "Are you sure?" prompts went ahead whatever was clicked, including removing
  a person, forgetting a host and disconnecting SimpleFIN
- Net worth's 7- and 30-day changes could compare against the wrong day
- After someone's access was narrowed, screens could keep showing data they
  were no longer allowed to see until the app restarted; net-worth history
  mixed snapshots from different budgets

### Security

- **Encryption in 1.0.0 did not encrypt the budget.** Turning it on saved a
  password check but left the database, its journal and every backup readable.
  1.1.0 encrypts the budget file for real (see Added). A budget that had
  encryption turned on in an earlier version is encrypted, with the same
  password, the first time it is unlocked after upgrading
- Backups exported without a password are labelled as readable by anyone who
  has the file
- The window's permissions are narrowed to what it uses: no direct file
  access, no network access beyond the app itself, and external links only to
  SimpleFIN and the project's GitHub page. Inline scripts are no longer
  allowed by the content security policy
- Sharing traffic is encrypted in transit, and each computer refuses to connect
  if the host's identity ever changes
- The key that proves a computer was paired is kept in the operating system's
  keychain where one is available. Pairing the same computer again replaces
  its earlier entry rather than adding a second
- Repeated failed sign-ins are slowed down, and a failed attempt reveals nothing
  about whether that login exists
- Access changes, deactivation and revoking a computer take effect on the very
  next request, not the next sign-in. Nobody can deactivate, demote or remove
  their own account
- All known vulnerabilities in third-party packages resolved; `npm audit`
  reports none

## [1.0.0] — late June or early July 2026

The first release, published quietly without an announcement. The exact date
was not recorded.

### Added

- **Bill Calendar** in month and list views, showing actual transactions or
  upcoming bills, with daily summaries, monthly expected income and expenses,
  and a 30-day upcoming-bills list
- **Dashboard** with net worth and its 7- and 30-day change, account balances,
  budget status, upcoming bills, recent activity and goal progress
- **Accounts** of seven types in twelve currencies, with net worth that treats
  credit cards and loans as liabilities, linked transfers between accounts,
  and statement reconciliation
- **Transactions** with a pending, cleared, reconciled and void workflow, split
  transactions, full-text search and filtering, and CSV export
- **Budgets** over five periods with optional rollover, templates (50/30/20,
  zero-based, minimalist and family), and editing and deleting
- **Categories**: over 35 built in plus your own, with subcategories, an
  auto-categorisation engine recognising hundreds of merchants, text and
  regular-expression rules, and batch categorisation by keyword
- **Recurring transactions** daily, weekly, every two weeks, monthly, quarterly
  or yearly, with detection of recurring charges in your history and a running
  total of what cancelled subscriptions save
- **Savings goals** of five types, with the monthly amount needed to stay on pace
- **Reports**: net worth and its history, cash flow, spending by category,
  income against expenses, monthly trends, savings rate and year-over-year
  comparison, exported to PDF or CSV
- **Import** from CSV, Excel, OFX, QFX and QIF with duplicate detection and an
  import history, and optional **SimpleFIN** bank sync
- **Payee analytics**, native bill **notifications**, full JSON **backup and
  restore** with reminders, and light, dark and system **themes**
- An encryption setting with an Argon2id-protected password. As a 1.1.0
  review found, it did not actually encrypt the budget file or backups — see
  1.1.0's Security notes
- Balances derived from the opening balance plus every transaction, rather
  than stored and updated, so a balance cannot drift out of step, and money
  handled with exact decimal arithmetic end to end
- A user agreement shown on first run, and sample data for screenshots and
  trying the app out, in `sample-data/`

### Security

- SimpleFIN credentials are kept in the application database rather than
  browser storage
- Path-traversal protection on all file operations, and a Content Security
  Policy to guard against script injection

[1.1.0]: https://github.com/mattmilano/indiBudget/releases/tag/v1.1.0
[1.0.0]: https://github.com/mattmilano/indiBudget/releases/tag/v1.0.0
