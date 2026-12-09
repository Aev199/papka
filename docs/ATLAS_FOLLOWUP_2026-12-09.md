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

### Stage 4 extension — stable Miller column widths and readable names (user request, revised)

Current layout.rs column_widths shrinks every column equally (base 220 px, minimum 150 px); view.rs resize changes the group's common width, so a deep trail can negate manual enlargement. Long names sharing dates/prefixes become indistinguishable.

Implement before Stage 5:
1. **Stable widths, no adaptive sizing.** Each column starts with the configured fixed default width unless it has an explicit stored width. Adding/removing columns, selection changes, listing loads and switching focus must not automatically resize existing columns. Keep horizontal scrolling instead of squeezing the trail to fit the viewport. No current-column expansion, automatic content fitting, middle elision or name wrapping. Retain ordinary end ellipsis and existing row height.
2. Drag a separator to resize only that column, using its actual rendered width, stable tab identity and directory path. Double-click the separator to fit that column to its content on demand, measuring with the actual rendered font and accounting for icons, badges and other reserved row space. The resulting width stays fixed until the next explicit adjustment. Remember widths per tab/catalog, including project/session restore, with bounded storage and backward-compatible migration. New tabs have independent widths. A reset to configured default width (not automatic sizing) is useful.
3. Show an unobtrusive tooltip containing the full, unchanged filename **only when the rendered name is actually clipped**. Determine clipping from text metrics and the available name-cell width, not character count. Use the same condition for mouse hover and keyboard navigation: after a short dwell on the highlighted item moved to with arrow keys, show the tooltip near its name without moving the pointer. On rapid key repeats or mouse movement to a different row, cancel obsolete pending tooltips. A name which fits must never get a tooltip. Hide immediately when the selection changes, the row leaves the viewport, the tab/column changes, a resize or scroll begins, or a modal/menu/rename operation takes precedence. Tooltip must not steal focus or intercept input, and must stay inside the window. Keep it visible long enough to read while the row remains selected/hovered. No tooltip for a hidden or stale row. No middle abbreviation.
4. Keep the selected row and current column visually anchored during explicit width changes; use actual per-column widths for reveal offsets, scroll extents, resize grips, drag hit testing, previews and departure snapshots. Suppress competing animations during manual resize. No background remeasurement may alter stored widths. Guard deferred callbacks by tab ID/path and layout generation.
5. Regression cases: deep paths and identical date prefixes, tiny/wide panes, fixed widths unaffected by navigation, independent drag and double-click fit, reset, tab move/reopen and project/session roundtrip; clipping checks for Cyrillic, Unicode, long names, icon/badge space, DPI/font size and narrow/wide widths; keyboard dwell cancellation, rapid arrow repeats, scroll/rename/modal suppression and reduced-motion settings. Confirm actual tooltips and column hit-testing on Windows GUI before release.

User explicitly rejected adaptive widths and smart/middle abbreviation. This is a revised plan addition, not yet implemented. Existing stage 5 network work follows it.

### Fixed-width implementation (first block)

Column layout now uses explicit folder widths stored with each tab, independent of path depth and viewport. Dragging changes only the selected column, double-click fits using current text metrics (bounded to 5,000 displayed entries, maximum 1,200 px), Alt+double-click resets to the configured default. Esc cancels the temporary drag. Widths persist in nullable SQLite JSON columns for live and project-return tabs, with 128 overrides per tab; reopening and moving tabs retains overrides. No adaptive resizing or middle elision. Deferred horizontal reveal checks actual widths. Clipped-name tooltip work remains pending. Previous Windows CI passed compilation, all workspace and standalone tests; production clock probe failed because it includes mode_motion.rs without linking core. Restored the independent animation enum and explicit conversions at the UI/core boundary; next CI must verify.

### Clipped-name tips (first implementation)

One tooltip state for pointer and keyboard selection; 450 ms dwell, optional 100 ms fade. Prepaint measures the actual name cell and text width using the rendered font, after icon/badge layout, and intersects with the vertical list and horizontal column viewport. Offscreen or fully fitting names never produce a tip. Candidate geometry/scroll changes restart dwell and stale tab/selection clears keyboard state. Arrow selection and keyboard parent navigation arm the tip without moving the pointer. The overlay has no click/occlusion handlers and is suppressed during resize, drag, menus and dialogs. GUI verification required, especially first-frame measurement, long unbroken names and pointer/keyboard interactions during horizontal scroll.

## Stage 5 — network discovery and direct UNC access (first block)

Windows-only sidebar section: explicit search/stop and direct UNC address entry. Uses WNet's connected, remembered and global provider enumeration with bounded depth/container count/result count and cooperative cancellation; no IP or port scans, credentials storage, automatic drive mappings or startup discovery. Results may be incomplete on modern Windows/domain policy; direct UNC entry remains available. One discovery and one address-resolution worker per window; OS calls may block despite cancellation. Address validation runs off UI thread, commits a typed DirectoryTarget only if the original tab/location is still active and request generation is current. UNC/DFS directory validation no longer duplicates metadata queries or resolves to the backing DFS target. Ordinary folder clicks, Back/Forward and new-tab routes still use existing synchronous validation; further stage 5 work required. CI 48262817427 passed all prior checks. Stage 4.1 manual GUI testing outstanding.

Stage 5 review: provider strings are bounded by their actual returned buffer; address validation rejects device/invalid UNC names; canceling or leaving the originating tab, switching panes, opening a modal or navigating elsewhere invalidates delayed transitions. Esc logically cancels an outstanding connect but an uninterruptible Windows I/O call still occupies its slot until it returns. Tooltip candidate geometry resets on active-tab identity changes. No release requested.

### Stage 5 — nonblocking navigation and bounded listing reads

Known network locations (sidebar, columns, history, new/reopened/duplicated tabs) now open lexically without synchronous metadata checks, showing normal background listing errors when unavailable. Explicit address entry still validates in a separate worker before committing. Back/Forward retains offline network visits rather than dropping them. Explicit reentry, tab revisit and F5 retry failed network listings. Network directory enumeration capped at three concurrent walks per window, prioritizing the active folder; pending forced refreshes of hidden paths invalidate cache instead of queueing needless walks. WNet universal name conversion handles a larger returned buffer. Offline Windows tests use a reserved .invalid name without contacting it. Blocking filesystem/shell calls outside navigation still require review; real SMB/DFS performance not measured. No release request.

Review: pending network refresh blocks history selection restoration until a current listing arrives; deferred refresh flags are consumed even when a forced request starts, so the flag cannot trigger repeated reads. Explicit address success refreshes any cached error. Listing completion does not restart preview reads while recursive search is active.

## Stage 6 — review against Beta 109 (first fixes)

Network CI 48268430456 failed on missing GPUI AppContext import, now fixed. Cancelled address request no longer repeatedly intercepts Esc. Failed directory listings now have bounded cache (16 non-visible slots with visible errors retained), and hidden dirty network listings invalidate rather than rescan. F5 prioritizes active directory. Universal-name result strings are read within the supplied buffer. Archive member normalization rejects unsafe names before listing/extraction, rather than exposing traversal/drive/device names or flattening them into valid files. This deliberately changes the previous test allowing ../escape.txt extraction; valid relative names remain supported. Tests added for these cases. Windows GUI and actual SMB testing still pending. No release request.

### Stage 6 — persistence and tab isolation review

Added a regression fixture that strips the new nullable columns to reproduce Beta 109's schema with actual saved session/project data, reopens/migrates, saves new per-tab modes and widths, then checks project return and existing history opt-out settings. Legacy two-pane session/project restores preserve offline right-hand paths; a malformed empty fallback cannot panic. Width keys use existing Windows path comparison and invalid nonfinite values cannot erase stored widths. New/reopened tabs explicitly start with empty selection and vertical scroll instead of inheriting shared handles; split/open-other and project transitions clear stale UI ownership. No auto adaptive width. Downgrading to older executables sharing a migrated database is not supported (old positional INSERT statements); back up profile SQLite before trying a test build. Windows CI pending.

Whole archive extraction now refuses invalid member names with an explicit error rather than silently publishing an incomplete folder. Valid members remain available for selective extraction. Added a regression test for no publication on unsafe names.

### Test build handoff

Windows CI 48269620826 passed all checks for b7c8638. The isolated test workflow stamps PAPKA_TEST_BUILD, packages Papka-Test.exe (separate file metadata and profile %LOCALAPPDATA%\\Papka-Test), and disables update checks/download/rollback. No production profile migration in the test executable. Normal builds retain unchanged profile and update behavior. Added regression test for profile selection and prioritized manual smoke checklist. Copy a closed production profile only into the test profile when explicitly testing migration; external files and project roots remain real. Test artifact is not an update-channel release. Latest source and isolated executable still need CI/build verification.
