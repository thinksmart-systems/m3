# Check operating premises against disclosures

## Why

A price alert can outlive the assumptions that justified waiting. The owner needs to see which premise changed and which disclosure to review.

## What changes

Add local `m3 monitor define|list|check` and a protected per-ticker condition file. Compare exact disclosed values against explicit thresholds or a sequence of consecutive declines. Report missing evidence for manual verification. A challenge pauses the ticker's valuation plan by default, preserving prior versions and owner judgments.

## Verification and rollback

Exercise the three verdicts, input and path validation, and idempotent plan pauses through core and CLI tests. Use `--no-pause-plan` for read-only checks. Stopping checks preserves conditions and leaves paused plans for owner review.

## Company page

Preserve the owner's wording with the active confirmed, owner-eligible judgment version. An explicit choice records a note, queues a question for human reading, or defines a numeric comparison for owner earnings per share or ROIC. Only numeric rules accept evidence for automatic evaluation. Existing numeric definitions keep their behavior when the new fields are absent.

Review the exact wording and rule before saving. Closing, editing, withdrawing confirmation, or changing workspace, company or judgment invalidates that review. Verify with headless Company tests and persisted mixed-mode checks. Disabling the editor leaves existing records intact.
