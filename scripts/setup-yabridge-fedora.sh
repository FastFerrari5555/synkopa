#!/usr/bin/env bash
# Set up a Wine + yabridge combo that can actually host Serum 2 on Fedora.
#
#   sudo scripts/setup-yabridge-fedora.sh
#
# Stock Wine cannot render Serum 2's GUI — it needs Direct2D 1.3 and
# DirectComposition, which upstream Wine only stubs (dcomp ... stub! fixmes,
# then a c0000409 fast-fail that libyabridge reports as "read: End of file").
# The fix is giang17's d2d1-dcomp Wine fork.
#
# NOTE: the COPR packaging of that fork (patrickl/wine-staging-dev) does NOT
# install on Fedora 45: it ships x86_64 only (multilib conflicts) and its
# `wine` metapackage requires font packages F45 no longer provides. So this
# script uses the fork's official release tarball instead — user-level, distro
# wine untouched.
#
# What this does (as the invoking user, no wine rpm changes):
#   1. downloads the latest wine-d2d1-dcomp release tarball + sha256 check
#      into ~/.local/opt/
#   2. installs the COPR's yabridge master snapshot + winetricks (the release
#      5.1.1 build predates Wine 10/11 and lacks the Serum 2 VST3 fixes)
#   3. refreshes the plugin bridges and the wine prefix (wineboot -u also
#      replaces any winetricks-installed DXVK dlls, whose path conflicts with
#      the fork's WineD3D+DComp renderer — yabridge issue #413)
#   4. runs fix-yabridge-rttime.sh
#
# To use the fork, launch Synkopa via scripts/test-plugin-iso.sh --gui, or:
#   PATH=~/.local/opt/wine-d2d1-dcomp-*/bin:$PATH SYNKOPA_PLUGIN_ISO=1 cargo tauri dev
set -euo pipefail

if [ "$(id -u)" -ne 0 ]; then
    echo "run me with sudo:  sudo $0" >&2
    exit 1
fi
REAL_USER="${SUDO_USER:?could not tell which user invoked sudo}"
REAL_HOME="$(getent passwd "$REAL_USER" | cut -d: -f6)"
as_user() { sudo -u "$REAL_USER" "$@"; }

echo "==> enabling COPR patrickl/wine-staging-dev (yabridge snapshot only)"
dnf copr enable -y patrickl/wine-staging-dev || true
dnf install -y yabridge winetricks

echo "==> finding latest wine-d2d1-dcomp release"
TAG_URL=$(curl -s https://api.github.com/repos/giang17/wine/releases \
    | python3 -c '
import json, sys
for r in json.load(sys.stdin):
    for a in r["assets"]:
        if a["name"].endswith("-x86_64.tar.xz"):
            print(a["browser_download_url"]); sys.exit()
')
[ -n "$TAG_URL" ] || { echo "!! no x86_64 release asset found" >&2; exit 1; }
TAG=$(basename "$TAG_URL" | sed 's/-x86_64.tar.xz//')

DEST="$REAL_HOME/.local/opt/$TAG"
if [ ! -x "$DEST/bin/wine" ]; then
    echo "==> downloading $TAG"
    as_user curl -sL -o "/tmp/$TAG.tar.xz" "$TAG_URL"
    as_user curl -sL -o "/tmp/$TAG.sha256" "${TAG_URL%.tar.xz}.sha256"
    SUM=$(awk '{print $1; exit}' "/tmp/$TAG.sha256")
    GOT=$(sha256sum "/tmp/$TAG.tar.xz" | awk '{print $1}')
    [ "$SUM" = "$GOT" ] || { echo "!! sha256 mismatch: $GOT != $SUM" >&2; exit 1; }
    as_user mkdir -p "$REAL_HOME/.local/opt"
    as_user tar -C "$REAL_HOME/.local/opt" -xf "/tmp/$TAG.tar.xz"
    rm -f "/tmp/$TAG.tar.xz" "/tmp/$TAG.sha256"
fi
[ -x "$DEST/bin/wine" ] || { echo "!! tarball layout unexpected: no $DEST/bin/wine" >&2; exit 1; }
echo "==> $("$DEST/bin/wine" --version)"

# A tarball install of yabridge would shadow the packaged files — park it.
YAB_DIR="$REAL_HOME/.local/share/yabridge"
if [ -d "$YAB_DIR" ] && ! rpm -qf "$YAB_DIR" >/dev/null 2>&1; then
    as_user mv "$YAB_DIR" "$YAB_DIR.bak.$(date +%Y%m%d%H%M%S)"
    echo "==> moved old $YAB_DIR aside"
fi
echo "==> re-syncing plugin bridges"
as_user yabridgectl sync
as_user yabridgectl status

echo "==> updating the wine prefix under the new build"
as_user env PATH="$DEST/bin:$PATH" wine wineboot -u || true

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
if [ -f "$SCRIPT_DIR/fix-yabridge-rttime.sh" ]; then
    echo "==> applying the RLIMIT_RTTIME fix"
    bash "$SCRIPT_DIR/fix-yabridge-rttime.sh"
fi

cat <<EOF

Done. Launch Synkopa with the fork on PATH (the --gui mode does this for you):
  ~/Downloads/synkopa/scripts/test-plugin-iso.sh --gui
or:
  PATH=$DEST/bin:\$PATH SYNKOPA_PLUGIN_ISO=1 cargo tauri dev

If a plugin still dies, get a real yabridge log:
  YABRIDGE_DEBUG_LEVEL=2 SYNKOPA_PLUGIN_ISO=1 cargo tauri dev
  # then look at /tmp/yabridge-*.log
EOF
