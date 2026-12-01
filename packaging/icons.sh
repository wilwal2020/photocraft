#!/usr/bin/env bash
# Regenerate every app icon from assets/app-icon/photocraft.svg (the full fox, the canonical
# master) and photocraft-small.svg (the close-up, for 48 px and below; see the README).
#
# Needs: resvg (brew install resvg / cargo install resvg). On macOS, iconutil also writes the
# .icns. The outputs are committed, so packaging never needs these tools.
#
#   packaging/icons.sh
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIR="$ROOT/assets/app-icon"
SVG="$DIR/photocraft.svg"
SMALL="$DIR/photocraft-small.svg"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

command -v resvg >/dev/null || { echo "error: resvg not found (brew install resvg)" >&2; exit 1; }

# The artwork is a full-bleed 512-unit tile (rx=112). macOS icons pad it to Apple's 824/1024 body
# grid (transparent margin). Windows and Linux use the whole tile, so their corners are as round
# as the other Craft apps' (#4478).
grep -q 'viewBox="0 0 512 512"' "$SVG" || { echo "error: expected viewBox=\"0 0 512 512\" in $SVG" >&2; exit 1; }
MAC="$TMP/mac.svg"
MAC_SMALL="$TMP/mac-small.svg"
sed 's/viewBox="0 0 512 512"/viewBox="-62 -62 636 636"/' "$SVG" >"$MAC"
sed 's/viewBox="0 0 512 512"/viewBox="-62 -62 636 636"/' "$SMALL" >"$MAC_SMALL"

render() { resvg -w "$2" -h "$2" "$1" "$3" </dev/null; }
# The close-up at 48 px and below, where the full figure stops reading.
pick() { if [ "$1" -le 48 ]; then echo "$2"; else echo "$3"; fi; }

render "$MAC" 1024 "$DIR/photocraft-1024.png"

# Linux hicolor theme.
for s in 16 24 32 48 64 128 256 512; do
  mkdir -p "$DIR/hicolor/${s}x${s}/apps"
  render "$(pick "$s" "$SMALL" "$SVG")" "$s" "$DIR/hicolor/${s}x${s}/apps/ai.storyteller.photocraft.png"
done
mkdir -p "$DIR/hicolor/scalable/apps"
cp "$SVG" "$DIR/hicolor/scalable/apps/ai.storyteller.photocraft.svg"
# The title bar's brand mark (about 20 pt).
render "$SMALL" 128 "$DIR/photocraft-small-128.png"
# The window and taskbar icon on Windows and Linux (drawn at 24-48 px there).
render "$SMALL" 256 "$DIR/photocraft-small-256.png"

# Windows .ico.
ICO_PNGS=()
for s in 16 20 24 32 40 48 64 128 256; do
  render "$(pick "$s" "$SMALL" "$SVG")" "$s" "$TMP/ico-$s.png"
  ICO_PNGS+=("$TMP/ico-$s.png")
done
(cd "$ROOT" && cargo run -q -p xtask -- ico "$DIR/photocraft.ico" "${ICO_PNGS[@]}")

# macOS .icns.
if command -v iconutil >/dev/null; then
  SET="$TMP/photocraft.iconset"
  mkdir -p "$SET"
  for s in 16 32 128 256 512; do
    render "$(pick "$s" "$MAC_SMALL" "$MAC")" "$s" "$SET/icon_${s}x${s}.png"
    render "$(pick $((s * 2)) "$MAC_SMALL" "$MAC")" $((s * 2)) "$SET/icon_${s}x${s}@2x.png"
  done
  iconutil -c icns -o "$DIR/photocraft.icns" "$SET"
else
  echo "warning: iconutil not found (macOS only); photocraft.icns not regenerated" >&2
fi
echo "icons written to $DIR"
