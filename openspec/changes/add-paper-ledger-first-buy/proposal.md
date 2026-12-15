# Record the first finite-cash simulated buy

## Why

A decision in the journal documents intent. A separate USD ledger lets the owner check which simulated buys actually consumed finite cash and which plan and judgment authorized each fill.

## What changes

Add local CLI commands `m3 ledger init|buy|reconcile` backed by protected `workbench/paper_ledger.json`. Serialize buys, check a post-plan cached quote against the linked active confirmation and willing price, and persist one fill per event. Replay Decimal cash debits, fees and shares before committing. D5 leaves dividends, splits, sells, delistings and cross-period attribution for future P8 work.

## Verification and rollback

Exercise competing debits, duplicate events, missed windows, revocation and corrupted balances in isolated workspaces. Stop submitting buys to freeze the account. Preserve the ledger for reconciliation without changing plans, confirmations or the decision journal.
