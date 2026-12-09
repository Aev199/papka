# Stage 1 — reliability and performance (2026-12-09)

Based on Beta 109 (ea05f10). Independent Papka implementation; no Atlas source copied.

- Folder sizes: at most three running background walks, explicit requests ahead of queued automatic ones; never automatically walk SMB/UNC or mapped network folders (existing path classifier). Cancel automatic walks when no longer visible or search is active. Blocking filesystem calls may finish before observing cancellation. Stale results cannot reenter cache. F5, file watcher events and operation receipts invalidate relevant aggregates. Partial sizes remain explicitly marked. No administrator service.
- Logical sizes count supported storage-filter files; directory reparse points and links are never followed. Root failures are incomplete rather than zero-success.
- Deterministic path tie-breaker in shared sorting, preserving existing ascending-name secondary order and folder-first policy.
- Next: archive staging, bounded extraction, progress/cancellation in transfer UI; then navigation. No beta release request for this commit.

Validation: regression tests cover queue bounds, request promotion/cancellation and stale results, path sorting, missing root and Windows junction. Windows CI required; real SMB acceptance remains manual.

## Archive safety and UI

ZIP/7z decoded output is staged on the destination volume. A whole archive publishes as one directory; selections publish completed top-level items separately with no overwrite on Windows. Cancel and pause use the existing exclusive transfer card. A late publish collision can leave already published complete roots; the error reports their count, no unsafe rollback. Decoded stream and metadata count limited to 64 GiB and 100,000 entries (solid 7z skipped streams count as work). Existing preview/open/clipboard extraction also uses staging and limits; only explicit extraction has live controls. No archive-specific journal receipts or undo/retry yet; archive jobs remain exclusive, not parallel with other transfers. Non-Windows fallback uses no-clobber hard links and directory creation, not atomic directory publication. Windows runner and real network manual tests required.

## Navigation visits (stage 2)

In-memory snapshots travel with each tab's history entry, not a path-keyed global history. Store active-folder selection/anchor/marks, vertical offsets of visible columns and horizontal Miller offset, restore only against visible listing paths. History bounded to 64 entries per direction; selections over 4096 are not restored rather than partially restored. Offsets are best-effort after layout, only for matching view modes. Primary tab switch and pane focus capture/restore, new tabs start empty. Further review: all alternate tab/project routes, asynchronous scroll layout and search palette stability. No release request.

Capture/restore now also covers tab close, reorder/move, split, pane close, and switching a project in/out of a pane. Workspace debug fingerprint deliberately omits presentation snapshots to avoid autosave churn. Scroll restoration and focus/selection behavior need Windows GUI verification. Search stability remains open.

### Search stability

Previous recursive-search rows stay visually present (dimmed) until a new batch or definitive empty result. Actions verify both generation and path; keyboard navigation is disabled for old rows. A matching selection can return by path as fresh batches arrive. At most two outstanding search walks per window; the latest generation waits for a free slot, canceled network I/O may still be blocked by the OS. Stop also cancels scheduled restarts. Manual Windows GUI verification remains necessary.

History restoration now waits for a new directory listing on Back/Forward and tab revisit, preventing stale selection from a cached listing while the folder was hidden. Clearing the quick filter no longer discards the pending snapshot. Search Stop invalidates outstanding results immediately (OS-level I/O can still take time to return).

## Stage 3: native cascades (first block)

Introduces shared native cascade state with actual parent-row placement, left-side fallback and viewport clamping, 150 ms hover delay and serial/ticket guards, short entrance fade, separate submenu keyboard navigation. Folder Create, staged-file actions, entry Copy As and labels now use the shared implementation. Right opens the default cascade; Up/Down/Enter and Left/Esc operate on an open child. Full main-menu keyboard navigation, Windows Shell extension cascades and ShellNew are still pending. Outside clicks close both panels. Manual GUI verification of hit-testing and layout is required.

Native group triggers can also be selected with Up/Down and opened with Enter/Right. Hovering other main-menu rows closes the active cascade. Main-menu keyboard support is limited to grouped triggers for now; conventional actions remain mouse/shortcut driven.

### ShellNew

Read-only discovery of registered Windows extension ShellNew entries, on a background worker; append supported types to Create. Supports NullFile, binary Data, and local FileName templates (absolute paths or standard ShellNew/Templates folders). No registry changes, Command or Handler execution. 16 MiB maximum per template, up to 128 types, discovery cached for the window lifetime. Creation uses the original target directory, the existing operation journal and no-clobber staged publishing; successful operations retain the existing undo semantics. Template content and type availability depend on installed applications. Actual Windows registry integration and menu hit-testing require manual testing.

### Windows extension cascades

System submenu roots and one nested level now use native cascade placement, delayed hover, click and arrow/Enter navigation; lazy expansion is deduplicated by menu serial and shell token. More deeply nested extension commands remain accessible through the native Explorer menu (Shift+right-click), not through Papka's cascade. Windows COM handlers retain their previous STA behavior and may block the UI briefly; network shell menus remain opt-in. Main-menu keyboard navigation still covers cascade groups rather than every flat command.

CI 48252193485: compile succeeded, 288 core tests passed and one failed (template document undo receipt). Use a normal staged payload with the write handle closed before taking its identity snapshot, and the existing Windows no-replace publication path. Preserve strict undo metadata checks.

### Main-menu keyboard navigation

Every ordinary visible menu action now registers its existing click callback as a keyboard command, without duplicating filesystem logic. Up/Down wrap over enabled rows, Enter invokes the focused action, Right opens a cascade, Left/Escape back out. Main menu and child panels track their scrolling. Stable row keys and opening serial guard against stale action callbacks. Breadcrumb and tab-list actions participate too. Disabled rows no longer execute on click. This needs Windows CI and GUI verification.

Review safeguards: menu paste/terminal actions refuse to target an unrelated folder after navigation fails. Creation prompt cannot open during an active transfer. Registry binary template cache limited to 32 MiB total. Keyboard registration also records the actual cascade trigger geometry.

## Per-tab views (additional requested feature)

List/Columns/Thumbnails are now tab-owned, with nullable SQLite view_mode columns for both live and project-return tabs; old group settings are inherited, including the previous session's thumbnail_panes flag. Requested modes are stored immediately, and a fade is scoped to a stable runtime tab ID so rapid switching cannot overwrite another tab. New tabs inherit the current tab's mode; moved/split/pinned/reopened tabs retain their own. Tests cover movement/reopening and SQLite/project-return roundtrip. CI 48255274352 failed due to missing ElementExt import; corrected in this batch. Windows validation still required.

## Stage 4 — sidebar and animation polish

Added 14 original duotone SVG sidebar icons, using the current theme tint and a translucent fill, not changing file type or toolbar icons. Shared row presentation covers places, drives, favourites, recents, project entries and actions; row keys use paths/project names rather than order indices. Current favourites and recents get an active marker. Retarget hover interpolation at the actual timestamp even without an intervening render. Sidebar disclosure animates absolute visible height, so asynchronous changes in row count or drive information do not multiply the old animation fraction by a new height. Tests cover between-frame reversal, resized disclosure and asset embedding. Manual Windows verification of SVG tint/opacity and drag hit-testing remains needed.

Retained file-view geometry and wheel glides now reset on actual tab identity changes, not tab index/count changes. Reordering an existing active tab preserves its motion; a different tab at the same index/path cannot inherit row/grid/column ghosts or deferred column reveal callbacks. Project restoration explicitly clears retained view animation state. Regression test covers isolation across panes.

### Stage 4 extension — readable Miller columns (user request)

Current layout.rs column_widths shrinks every column equally (base 220 px, minimum 150 px); view.rs resize changes the group's common width, so a deep trail can negate manual enlargement. Long names sharing dates/prefixes become indistinguishable.

Implement before Stage 5:
1. Add a pure width planner for variable-width columns. Prioritize the current directory, compact ancestors, preserve horizontal scrolling rather than forcibly shrinking manual widths. Compute automatic width from actual font metrics and cached listing metadata, with bounded measurement work, stable once the listing is available; do not resize on every selection or hover. Initial automatic maximum around 420–480 logical px (tune by GUI testing); never let a single unusually long name dominate the viewport. Optional preview remains secondary.
2. Make each separator resize its own column, using actual rendered start width and stable tab identity + directory path. Double-click fits the column to content. Provide reset to automatic sizing; explicit widths take priority over automatic sizing. Remember manual width per tab/catalog, persist with session/project data with bounded storage and backward-compatible migration. Keep newly opened tabs independent.
3. Show the full filename on hovering a truncated name, and provide middle elision where useful (preserve date/prefix and meaningful suffix/extension, Unicode-safe). No wrapping or row-height changes. Accessible full names and unchanged rename/copy behavior.
4. Keep the current column/selection visually anchored during width changes; use the actual variable widths for reveal, scroll extents, resize grips, drag hit testing, preview placement and departure snapshots. Suppress competing animation during manual resize; retarget automatic width changes without oscillation. Never allow an asynchronous listing or deferred reveal from a different tab to move the current one.
5. Regression cases: deep paths and identical date prefixes, tiny and wide panes, manual width unaffected by more ancestors, double-click fit/reset, switch/move/reopen tabs, project/session roundtrip, resize during network listing load, light/dark theme and reduced-motion setting. Confirm on Windows GUI before release.

This is an agreed plan addition, not yet implemented. Existing stage 5 network work follows it.
