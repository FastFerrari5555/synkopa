#!/usr/bin/env bash
# Plugin process-isolation (SYNKOPA_PLUGIN_ISO) test runs.
#
#   scripts/test-plugin-iso.sh           all automated gates (fmt, clippy, Rust + UI tests)
#   scripts/test-plugin-iso.sh --quick   just the plugin-iso crate tests (the lifecycle proof)
#   scripts/test-plugin-iso.sh --workers list running plugin workers (for a manual kill -9)
#   scripts/test-plugin-iso.sh --gui     launch the app with isolation on, then do a manual
#                                        crash/respawn check (see the printed steps)
set -euo pipefail
cd "$(dirname "$0")/.."

say()  { printf '\n== %s ==\n' "$*"; }
ok=0; fail=0
gate() { # gate <name> <cmd...>
    say "$1"; shift
    if "$@"; then ok=$((ok+1)); else fail=$((fail+1)); echo "FAILED: $*"; fi
}

workers() {
    # A worker is this same binary re-exec'd with WAVE_PLUGIN_WORKER=1.
    local p
    for p in /proc/[0-9]*/environ; do
        # grep opens the file itself: unreadable/vanished processes are silent
        if grep -aq 'WAVE_PLUGIN_WORKER=1' "$p" 2>/dev/null; then
            echo "${p%/environ}" | grep -o '[0-9]*$'
        fi
    done
    return 0
}

case "${1:-}" in
    --quick)
        exec cargo test -p wave-plugin-iso
        ;;
    --workers)
        workers
        exit 0
        ;;
    --gui)
        say "Launching Synkopa with plugin isolation (SYNKOPA_PLUGIN_ISO=1)"
        cat <<'EOF'
Manual check, once the app is up:

  1. Add a hosted plugin (VST3/CLAP/LV2 effect, or a plugin instrument).
  2. Play audio through it; open its editor — it opens as a floating
     window owned by the worker process.
  3. In another terminal, find the worker and kill it:

       scripts/test-plugin-iso.sh --workers     # lists worker pids
       kill -9 <pid>

  4. Expected: audio keeps running, a notice names the crashed plugin,
     and a fresh worker comes up with the plugin's last state
     (~ a second of silence from that slot). `ps` shows the new child.

  Offline renders and plugin scans still run in-process/scan-workers —
  only live plugins are isolated.
EOF
        # yabridge plugins (e.g. Serum 2) need the d2d1-dcomp Wine fork on PATH;
        # it lives alongside the distro wine, installed by setup-yabridge-fedora.sh.
        for d in "$HOME"/.local/opt/wine-d2d1-dcomp-*/bin; do
            [ -x "$d/wine" ] && export PATH="$d:$PATH"
        done
        cd app
        # WINEDEBUG=-all: the dcomp Present fixme stream would otherwise pipe
        # thousands of lines/sec; WINEFSYNC: cheaper waits for the host threads.
        exec env SYNKOPA_PLUGIN_ISO=1 WINEDEBUG=-all WINEFSYNC=1 cargo tauri dev
        ;;
    "") ;;
    *) echo "unknown option: $1 (try --quick, --workers, --gui)" >&2; exit 2 ;;
esac

gate "fmt" cargo fmt --check
gate "clippy (plugin-iso, warnings denied)" cargo clippy -p wave-plugin-iso --all-targets -- -D warnings
gate "plugin-iso tests (spawn -> process -> kill -> respawn -> shutdown)" cargo test -p wave-plugin-iso
gate "engine telemetry frame layout" cargo test -p wave-engine --test underruns
gate "host ParamInfo derives" cargo test -p wave-vst3 -p wave-clap -p wave-lv2
gate "app compiles" cargo check -p wave-app
say "UI tests"
if (cd ui && npx vitest run src/lib/logic.test.ts src/state/rtGuard.test.ts src/lib/i18n.test.ts && npx tsc --noEmit); then
    ok=$((ok+1))
else
    fail=$((fail+1)); echo "FAILED: UI tests"
fi

say "done: $ok gates passed, $fail failed"
[ "$fail" -eq 0 ]
