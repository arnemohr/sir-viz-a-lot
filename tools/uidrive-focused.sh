#!/usr/bin/env bash
# tools/uidrive-focused.sh — focus-guarded wrapper around uidrive (007-T4.3).
#
# T3.1's driven-capture report: a synthetic click/key can land on the wrong
# window if focus drifted between "the app is the frontmost process" and
# "the CGEvent actually posts" — another window can steal focus in the gap
# (a notification, a previous osascript call settling, Spotlight, ...).
# uidrive itself has no notion of *which* app it's driving; it just posts a
# CGEvent at a screen point. This wrapper is the house fix: re-assert
# frontmost-by-pid immediately before the action, run it, then verify
# frontmost-by-pid again immediately after — so a capture session either
# ran against the intended window start-to-finish, or this script says so
# instead of silently producing a screenshot of the wrong thing.
#
# Usage:
#   tools/uidrive-focused.sh <pid> <uidrive-arg>...
#
# Example:
#   tools/uidrive-focused.sh "$(pgrep -x rmap)" click 400 300
#   tools/uidrive-focused.sh "$(pgrep -x rmap)" key 53   # Escape
#
# Requires: `swiftc -O -o /tmp/uidrive tools/uidrive.swift` already run once
# (see README.md in this directory) — this script does not compile it.
# Same Accessibility / Screen Recording permissions as uidrive itself.

set -euo pipefail

if [[ $# -lt 2 ]]; then
    echo "usage: $0 <pid> <uidrive-arg>..." >&2
    exit 2
fi

pid="$1"
shift

if ! [[ "$pid" =~ ^[0-9]+$ ]]; then
    echo "uidrive-focused: '$pid' is not a numeric pid (did the app crash / not launch?)" >&2
    exit 2
fi

uidrive_bin="${UIDRIVE_BIN:-/tmp/uidrive}"
if [[ ! -x "$uidrive_bin" ]]; then
    echo "uidrive-focused: $uidrive_bin not found or not executable — run" >&2
    echo "  swiftc -O -o /tmp/uidrive tools/uidrive.swift" >&2
    echo "first (see tools/README.md), or set UIDRIVE_BIN." >&2
    exit 2
fi

frontmost_pid() {
    osascript -e 'tell application "System Events" to unix id of first process whose frontmost is true' 2>/dev/null || true
}

set_frontmost() {
    osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $pid) to true" >/dev/null
}

# ── before: re-assert frontmost ─────────────────────────────────────────
set_frontmost
before="$(frontmost_pid)"
if [[ "$before" != "$pid" ]]; then
    echo "uidrive-focused: WARNING — pid $pid did not become frontmost (frontmost is $before); proceeding anyway" >&2
fi

# ── the action ───────────────────────────────────────────────────────────
"$uidrive_bin" "$@"

# ── after: verify frontmost held ────────────────────────────────────────
after="$(frontmost_pid)"
if [[ "$after" != "$pid" ]]; then
    echo "uidrive-focused: WARNING — pid $pid is no longer frontmost after the action (frontmost is now $after)." >&2
    echo "  The action above may have landed on the wrong window; do not trust a capture taken right after this." >&2
    exit 1
fi
