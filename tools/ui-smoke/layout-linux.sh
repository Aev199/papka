#!/usr/bin/env bash
# Opt-in: real GPUI layout and click dispatch. No compositor or screenshots.
set -eu
cd "$(dirname "$0")/../.."
box=$(mktemp -d "${TMPDIR:-/tmp}/papka-layout.XXXXXXXX")
trap 'rm -rf -- "$box"' EXIT
mkdir "$box/files" "$box/profile" "$box/other"
export USERPROFILE="$box/files" LOCALAPPDATA="$box/profile"
export PAPKA_TEST_BUILD=1 PAPKA_UI_TRACE=1 PAPKA_LAYOUT_TEST="$box"
mkdir -p "$box/overlay/files" "$box/overlay/profile"
USERPROFILE="$box/overlay/files" LOCALAPPDATA="$box/overlay/profile" PAPKA_LAYOUT_TEST="$box/overlay" \
    cargo test --locked -p filemanager-desktop layout_smoke::overlay_scroll -- --exact --ignored --nocapture
python3 tools/ui-smoke/preview-workbook.py "$box/Ведомость.xlsx" --layout
cargo test --locked -p filemanager-desktop layout_smoke::status_and_sidebar -- --exact --ignored --nocapture
# Read only the bounded, anonymous Papka-Test trace.
awk -F, '$2 == 0 && $14 > 0 {seen[$14]=1}
    END {exit !(seen[640] && seen[804] && seen[1200])}' "$box/profile/Papka-Test/ui-frames.csv"

# Run the asynchronous command loop separately so no other Explorer instance
# shares its journal, profile or fixture.
mkdir "$box/items" "$box/items/files" "$box/items/profile"
export USERPROFILE="$box/items/files" LOCALAPPDATA="$box/items/profile" PAPKA_LAYOUT_TEST="$box/items"
# Build our own one-file fixture. No user archive or network access.
python3 - "$PAPKA_LAYOUT_TEST/zip-check.zip" <<'PY'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1], "x") as archive:
    archive.writestr("plan.txt", "isolated")
PY
timeout 120s cargo test --locked -p filemanager-desktop layout_smoke::creation::new_items -- --exact --ignored --nocapture
