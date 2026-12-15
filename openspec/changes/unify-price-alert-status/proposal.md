# Unify price alerts and waiting plan status

## Why

An owner can ask for a reminder without naming a willing price. Company, Today and the CLI must agree on what was reached, when the quote was observed and whether the linked confirmation still applies.

## What changes

Use the same Decimal evaluation for the latest plan in all three surfaces. Keep the existing CLI `data.trigger` shape, allowing absent willing prices and distances. Expose quote provenance, plan and judgment versions, validity reason and paper eligibility alongside it. Today includes the same evaluations in `data.plan_statuses` by ticker. Only a willing-price hit with an active confirmation and a valid plan qualifies.

## Verification and rollback

Check alert-only and mixed thresholds, re-entry, missing and stale sessions, expiration, replacement and revocation. Existing plans and episode keys require no migration. Reverting the reader changes preserves saved versions and resolutions.
