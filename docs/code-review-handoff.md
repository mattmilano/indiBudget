# indiBudget 1.1.0 code review handoff

> **Resolution (2026-12-14).** Every finding below, P0 to P2 including performance, was addressed on
> branch `claude/fix-reports-view-import-GLkJ2` before 1.1.0's release, with regression tests for each
> acceptance criterion: 389 Rust tests and 121 frontend tests pass, and the production build is clean.
> Changes are listed under 1.1.0 in [CHANGELOG.md](../CHANGELOG.md). Two items need checking on real
> computers, as this review also noted: desktop end-to-end use on Windows, macOS and Linux (file
> pickers, imports, exports, PDF, links and notifications under the narrowed permissions), and backup
> recovery and shared editing across two machines. SimpleFIN was tested against a local stand-in server,
> not the live service. Beyond the review, the Payees screen now gets its totals from a summary
> computed where the budget is kept, so no screen reads the whole transaction list any more.

Reviewed [commit `31746e1`](https://github.com/mattmilano/indiBudget/commit/31746e1cef6d28707ea3c13d2a97db79b5575887) against the [feature list](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/FEATURES.md). All findings below are open at that revision. The priorities are recommendations for maintainers.

**Start with encryption and restore integrity.** People can reasonably believe that locking the app protects the database and that a successful restore preserves their balances. Neither assumption held up in this review. Correct the user-facing claims immediately and add regression tests before changing storage or migrating existing budgets.

| Priority | Recommended sequence |
| --- | --- |
| P0 | Correct the encryption claims, protect stored data, and make backup restoration reliable. |
| P1 | Prevent incorrect balances, missing imports, stale private data, conflicting edits, and failed large-budget reads. |
| P2 | Reduce work on common screens and complete the settings and reports users already see. |

## P0 · Protect stored data and make recovery reliable

### 1. Make the encryption setting reflect actual protection

[Settings](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src/views/SettingsView.vue#L700-L725) promises encryption at rest. [Enabling encryption](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/services/encryption.rs#L88-L108) encrypts a verification value and saves configuration. The [SQLite connection](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/database/mod.rs#L59-L79) and [transaction writes](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/database/repository.rs#L382-L408) do not use that key. [JSON exports](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/services/backup.rs#L96-L104) also contain readable financial data.

- [ ] Correct the Settings text and feature documentation. Clearly label plaintext exports.
- [ ] Choose an encrypted storage implementation, such as SQLCipher, and plan an interruption-safe migration. Preserve a recoverable original until the new database has been verified.
- [ ] Gate local and shared reads and writes while locked. Clear cached financial data when locking. Offer authenticated encryption for backups.
- [ ] Test a populated budget through enable, restart, wrong password, unlock, password change, lock, and recovery. Verify that the database and journal files protect a known synthetic transaction and that encrypted exports round-trip.

### 2. Preserve balances and every dependent record on restore

The [legacy account fallback](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/services/backup.rs#L144-L160) replaces an explicit zero opening balance with the current balance. The [account repository](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/database/repository.rs#L334-L351) then adds the imported transactions again.

[Export ordering](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/database/repository.rs#L506-L516) can put newer split children before their parent. The [restore loop](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/services/backup.rs#L120-L141) treats every SQLite constraint violation as a duplicate, including foreign-key failures. It can leave partial changes in place and return the source file's counts. [Export](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/services/backup.rs#L41-L63) also uses active-only account queries and omits cancellation history.

- [ ] Distinguish an absent legacy field from an explicit zero. Define separate behavior for merging and restoring into an empty database.
- [ ] Export one consistent snapshot, including inactive records needed by other rows. Document which local settings and credentials are intentionally excluded.
- [ ] Validate references, insert parents first, and restore inside one transaction. Only skip confirmed duplicates. Roll back on unexpected errors and report actual counts.
- [ ] Round-trip the fixtures below into a fresh database. Compare IDs, references, balances, split totals, and counts. A broken reference must leave the destination unchanged.

## P1 · Financial correctness and privacy

| Finding | Change and acceptance test |
| --- | --- |
| [Reports](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/services/reports.rs#L55-L76) and [transaction summaries](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src/views/TransactionsView.vue#L186-L204) count split parents and children. [Balance queries](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/database/repository.rs#L276-L314) exclude split parents but include voids. | Share one rule for posted amounts across balances, budgets, and reports. A $70 expense split into $30 and $40 must contribute $70 once. A voided expense must contribute zero. |
| [Cash flow](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/commands/mod.rs#L1191-L1218) starts with today's balance, then applies the selected period again. The [income breakdown](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/services/reports.rs#L203-L222) calls an expense-only helper. | Reconstruct the balance immediately before the period. Group income and expenses separately. With $200 opening, $50 income, and $30 spending, expect $220 closing and $50 categorized income. Later activity must have no effect. |
| [Transfers](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/commands/mod.rs#L433-L491) and [splits](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src/services/api.ts#L281-L334) span independent writes. The [balance calculation](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/database/repository.rs#L255-L265) infers transfer direction from the description. | Move each operation into one backend transaction and store direction explicitly. Simulate a failed second write and verify full rollback. Editing a description must preserve both balances. |
| [SimpleFIN duplicate checks](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src/services/api.ts#L336-L381) fall back to matching text and amount even when external IDs differ. | Store the provider ID in a dedicated field with account-scoped uniqueness. Batch imports and flag ambiguous matches for review. Import two identical purchases and a refund with three IDs, then repeat the batch. Expect three rows after both runs. |
| [SimpleFIN settings](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src/services/simplefin.ts#L27-L59) serialize the credential-bearing URL into ordinary settings and return it to JavaScript. | Move the credential to OS-protected storage and authenticated requests to Rust. Test migration, unavailable keychain behavior, and removal on disconnect. |
| [Account](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src/stores/accounts.ts#L29-L40) and [transaction](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src/stores/transactions.ts#L33-L49) stores retain old data after a denied refresh. [Net-worth history](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src/views/ReportsView.vue#L232-L281) shares one local key across budgets. | Clear sensitive state on identity, permission, or budget changes. Discard late responses from prior sessions. Scope snapshots to the authorized budget. Test switching from full to restricted access without restarting. |
| The [version check and update](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/boundary/commands/money.rs#L167-L194) acquire the database connection separately. Concurrent saves could both pass the check. | Check the expected version and write atomically. Run two simultaneous saves based on the same version. One must succeed and the other must report a conflict while preserving the draft. |

## Performance

**P1 · Paginate before sending results.** The [Transactions view](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src/views/TransactionsView.vue#L466-L473) fetches every row and [slices locally](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src/views/TransactionsView.vue#L164-L170). The [sharing protocol](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/net/frame.rs#L10-L16) limits each message to 8 MiB. A synthetic 20,000-row result occupied 9,380,069 bytes as compact JSON, above that limit. Actual size depends on row content.

- [ ] Move filters, stable pagination, counts, and summary totals into backend queries. Include a unique tie-breaker in the sort order. Test paging over a shared budget with 20,000 or more rows and verify totals across all pages.
- [ ] **P2** Measure [budget status](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/commands/mod.rs#L618-L644), which loads all history and scans it for each budget. Restrict by relevant periods and group spending once per category and period.
- [ ] **P2** Profile [balance reads](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/database/repository.rs#L276-L315) and time spent holding the [connection mutex](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/database/mod.rs#L137-L146). Preserve decimal precision and compare optimized results against a full recomputation.
- [ ] **P2** Load [PDF dependencies](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src/views/ReportsView.vue#L16-L17) on export. The production Reports chunk was 631.44 kB minified and 209.51 kB gzipped. Compare build output and verify PDF export still works.

## P2 · Complete existing features and tighten defaults

| Area | Acceptance test |
| --- | --- |
| [Budget rollover](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/src/services/reports.rs#L269-L314) | Carry unused funds into the next period only when enabled. Cover a month and year boundary. |
| [SimpleFIN auto-sync](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src/services/simplefin.ts#L295-L318) and [bill reminders](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src/views/SettingsView.vue#L170-L190) | Wire the saved preferences into startup or scheduled checks. Verify daily, weekly, disabled, and offline behavior without duplicate actions. |
| [Live updates](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src/stores/multiuser.ts#L226-L253) | Financial views must consume change notices and full-refresh requests. Test with two clients, including a missed notification and an unsaved edit. |
| [Net-worth comparisons](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src/views/ReportsView.vue#L274-L306) | Use the most recent snapshot on or before each cutoff. Verify distinct 7-day and 30-day changes with 90 days of data. |
| [Tauri permissions](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/capabilities/default.json) and [content security policy](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/src-tauri/tauri.conf.json) | Narrow home-directory access and remove inline script allowances where feasible. Retest file pickers, imports, exports, and sharing on supported platforms. |

## Verification record

| Check at the reviewed commit | Result |
| --- | --- |
| `npm test` | 27 tests passed across 5 files. |
| `npm run build` | Type checking and production build passed with a chunk-size warning. |
| SQLite model using repository migrations and queries | A $0 opening balance plus $100 income became $200 after modeled restore. In a separate fixture with four rows, both split children failed foreign-key checks and two rows remained. |
| Actual TypeScript helpers with mocked backend calls | SimpleFIN accepted one of three distinct records. Both Pinia stores retained prior records after a denied fetch. |
| Native application and sharing | Rust tests and desktop end-to-end checks remain unverified. Cargo and WebKitGTK development files were unavailable in the review environment. |

The SQLite checks modeled the restore logic. They did not run the Rust importer. The payload measurement was a serialization estimate. No live bank account or household data was used.

For the next verification pass, add the fixtures above to the repository, run `cargo test --locked --manifest-path src-tauri/Cargo.toml` with the [native prerequisites](https://github.com/mattmilano/indiBudget/blob/31746e1cef6d28707ea3c13d2a97db79b5575887/README.md#prerequisites), and exercise backup recovery and shared editing on two desktop clients.

## Optional product backlog

After recovery and accounting tests pass, consider an audit history with undo, account-level sharing, reconciliation history, low-balance forecasts, irregular-expense planning, debt payoff comparisons, and currency conversion. These are product proposals separate from the documented feature gaps.
