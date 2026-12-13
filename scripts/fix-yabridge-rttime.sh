#!/usr/bin/env bash
# Fix the "RLIMIT_RTTIME is set to 10666 us / yabridge may crash" warning under
# PipeWire + rtkit (see ~/.local/share/yabridge/README.md, "realtime" section).
#
#   sudo scripts/fix-yabridge-rttime.sh     then REBOOT (limits apply at login)
#
# Two changes:
#  1. Realtime privileges for your user (rtprio, unlimited RTTIME + memlock):
#     PipeWire then grants realtime directly instead of going through rtkit,
#     which is what caps a client's RLIMIT_RTTIME at its 200 ms default.
#  2. rtkit's client cap raised as well, so even when rtkit IS used (JACK
#     clients always go through it) it no longer clamps the process to 200 ms.
set -euo pipefail

if [ "$(id -u)" -ne 0 ]; then
    echo "run me with sudo:  sudo $0" >&2
    exit 1
fi
USER_TO_FIX="${SUDO_USER:?could not tell which user invoked sudo}"

cat > /etc/security/limits.d/50-realtime-audio.conf <<EOF
# Full realtime privileges for $USER_TO_FIX (yabridge + audio work).
$USER_TO_FIX - rtprio 95
$USER_TO_FIX - rttime -1
$USER_TO_FIX - memlock -1
EOF
echo "wrote /etc/security/limits.d/50-realtime-audio.conf"

cat > /etc/rtkit.conf <<'EOF'
# rtkit grants realtime scheduling to unprivileged clients — but caps their
# RLIMIT_RTTIME so a runaway RT thread cannot starve the machine. The default
# cap (200 ms of CPU per RT period) makes plugin bridges like yabridge refuse
# or crash. One second of slop per grant is still bounded but ample.
# Keys the daemon accepts: MaxRealtimePriority, MaxNICEPriority, RTTimeUSecMax,
# ActionsMax, ActionsBurstUSec, ActionsPerBurstMax, CanaryWatchdogSec.
RTTimeUSecMax=1000000000
EOF
echo "wrote /etc/rtkit.conf (RTTimeUSecMax raised to ~16 min/grant)"

cat <<'EOF'

Now:
  1. reboot (or fully log out and back in — pam applies limits at login)
  2. log in, then verify before launching Synkopa:
       ulimit -R          # expect: unlimited
  3. relaunch the app with isolation and re-add/retry Serum2:
       cd ~/Downloads/synkopa/app && SYNKOPA_PLUGIN_ISO=1 cargo tauri dev
EOF
