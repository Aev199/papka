# Stage 1 — reliability and performance (2026-12-09)

Based on Beta 109 (ea05f10). Independent Papka implementation; no Atlas source copied.

- Folder sizes: at most three running background walks, explicit requests ahead of queued automatic ones; never automatically walk SMB/UNC or mapped network folders (existing path classifier). Cancel automatic walks when no longer visible or search is active. Blocking filesystem calls may finish before observing cancellation. Stale results cannot reenter cache. F5, file watcher events and operation receipts invalidate relevant aggregates. Partial sizes remain explicitly marked. No administrator service.
- Logical sizes count supported storage-filter files; directory reparse points and links are never followed. Root failures are incomplete rather than zero-success.
- Deterministic path tie-breaker in shared sorting, preserving existing ascending-name secondary order and folder-first policy.
- Next: archive staging, bounded extraction, progress/cancellation in transfer UI; then navigation. No beta release request for this commit.

Validation: regression tests cover queue bounds, request promotion/cancellation and stale results, path sorting, missing root and Windows junction. Windows CI required; real SMB acceptance remains manual.
