#!/usr/bin/env bash
# Set up a Wine + yabridge combo that can actually host Serum 2 on Fedora.
#
#   sudo scripts/setup-yabridge-fedora.sh    then REBOOT
#
# Stock Wine cannot render Serum 2's GUI — it needs Direct2D 1.3 and
# DirectComposition, which upstream Wine does not implement (black window /
# crash after plugin init). The COPR patrickl/wine-staging-dev packages
# giang17's d2d1-dcomp patch stack on top of wine-staging, plus a yabridge
# master snapshot that carries the Serum 2 VST3 fixes and compatibility with
# Wine >= 9.22 (release yabridge 5.1.1 predates Wine 10/11).
#
# What this does:
#   1. enables the COPR and upgrades wine* to the patched build
#   2. installs the packaged yabridge master snapshot
#   3. moves the old ~/.local/share/yabridge tarball install aside so
#      yabridgectl sync regenerates the plugin bridges against the new build
#   4. runs fix-yabridge-rttime.sh for the RLIMIT_RTTIME warning
#
# Deliberately NOT installed: wine-dxvk — Serum 2 renders via WineD3D/DComp in
# this fork; DXVK reintroduces the black-box flicker (yabridge issue #413).
set -euo pipefail

if [ "$(id -u)" -ne 0 ]; then
    echo "run me with sudo:  sudo $0" >&2
    exit 1
fi
REAL_USER="${SUDO_USER:?could not tell which user invoked sudo}"
REAL_HOME="$(getent passwd "$REAL_USER" | cut -d: -f6)"

echo "==> enabling COPR patrickl/wine-staging-dev"
dnf copr enable -y patrickl/wine-staging-dev

echo "==> upgrading wine* to the d2d1-dcomp build"
dnf upgrade -y 'wine*'

# The COPR wine releases are numbered >= 100; Fedora's are single-digit. If a
# distro build won (it can outrank the COPR on version), force the COPR one.
WINE_REL="$(rpm -q --qf '%{RELEASE}' wine)"
if [[ ! "$WINE_REL" =~ ^10 ]]; then
    echo "!! installed wine is the Fedora build ($WINE_REL), forcing the COPR build"
    dnf install -y --allowerasing --repo='copr:copr.fedorainfracloud.org:patrickl:wine-staging-dev' 'wine*'
fi
WINE_REL="$(rpm -q --qf '%{RELEASE}' wine)"
if [[ "$WINE_REL" =~ ^10 ]]; then
    echo "==> patched wine installed: $(rpm -q wine)"
else
    echo "!! still on $WINE_REL — the d2d1/dcomp GUI fixes will be missing" >&2
fi

echo "==> installing yabridge (master snapshot) + winetricks"
dnf install -y yabridge winetricks

# A tarball install shadows the packaged files — park it so sync picks the new build.
YAB_DIR="$REAL_HOME/.local/share/yabridge"
if [ -d "$YAB_DIR" ] && ! rpm -qf "$YAB_DIR" >/dev/null 2>&1; then
    mv "$YAB_DIR" "$YAB_DIR.bak.$(date +%Y%m%d%H%M%S)"
    echo "==> moved old $YAB_DIR aside"
fi

echo "==> re-syncing plugin bridges as $REAL_USER"
sudo -u "$REAL_USER" yabridgectl sync
sudo -u "$REAL_USER" yabridgectl status

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
if [ -f "$SCRIPT_DIR/fix-yabridge-rttime.sh" ]; then
    echo "==> applying the RLIMIT_RTTIME fix"
    bash "$SCRIPT_DIR/fix-yabridge-rttime.sh"
fi

cat <<'EOF'

Now:
  1. reboot (pam limits and the new wine apply cleanly from a fresh login)
  2. verify: ulimit -R → unlimited; wine --version → wine-11.2x (Staging)
  3. relaunch and retry Serum2:
       cd ~/Downloads/synkopa/app && SYNKOPA_PLUGIN_ISO=1 cargo tauri dev

If Serum2 still dies, get a real yabridge log:
  YABRIDGE_DEBUG_LEVEL=2 SYNKOPA_PLUGIN_ISO=1 cargo tauri dev
  # then look at /tmp/yabridge-*.log
EOF
