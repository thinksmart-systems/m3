# Scoped Alan companion

## Why

The existing workspace session can see more than the selected excerpts. Its transcript cannot serve as independent evidence after chat deletion.

## What Changes

Add a single-company inference boundary, deterministic offline citation verification and protected storage. Expose `m3 companion verify`, `show` and `clear-chat`. Existing Alan sessions, MCP, desktop and owner confirmation remain unchanged.

## Impact

The new schema-v1 records live under `workbench/companion/`. Disabling model submission leaves offline review available. No migration, new dependency or provider call is required.

## C3 extension

Add opt-in `companion run --live` for tool-free, account-specific Alan Host generations.
Record round and cutoff metadata on verified findings and reserve each call in the
protected usage ledger. Offline verification and review remain available independently.
