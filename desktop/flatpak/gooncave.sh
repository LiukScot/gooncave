#!/bin/sh
# Chromium keeps its shared memory in TMPDIR, which must be private to the app.
export TMPDIR="$XDG_RUNTIME_DIR/app/$FLATPAK_ID"
export GOONCAVE_CORE=/app/lib/gooncave/gooncave-desktop
zypak-wrapper /app/lib/electron/electron /app/lib/gooncave/electron "$@"
status=$?
# RESTART_INTO_UPDATE in desktop/electron/main.js: this sandbox keeps the version it started with,
# so the portal opens the installed one in a new sandbox.
[ "$status" -eq 75 ] && exec flatpak-spawn --latest-version gooncave
exit "$status"
