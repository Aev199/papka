#!/usr/bin/env bash
# Opt-in: real GPUI layout and click dispatch. No compositor or screenshots.
set -eu
cd "$(dirname "$0")/../.."
box=$(mktemp -d "${TMPDIR:-/tmp}/papka-layout.XXXXXXXX")
trap 'rm -rf -- "$box"' EXIT
mkdir "$box/files" "$box/profile" "$box/other"
export USERPROFILE="$box/files" LOCALAPPDATA="$box/profile"
export PAPKA_TEST_BUILD=1 PAPKA_UI_TRACE=1 PAPKA_LAYOUT_TEST="$box"
cargo test --locked -p filemanager-desktop layout_smoke::status_and_sidebar -- --exact --ignored --nocapture
# Read only the bounded, anonymous Papka-Test trace.
awk -F, '$2 == 0 && $14 > 0 {seen[$14]=1}
    END {exit !(seen[640] && seen[804] && seen[1200])}' "$box/profile/Papka-Test/ui-frames.csv"
