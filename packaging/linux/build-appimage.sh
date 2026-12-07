#!/usr/bin/env bash
# Builds target/appimage/Water_Activity-<version>-x86_64.AppImage from a release build.
# Needs: the pinned Rust toolchain, zig, cargo-zigbuild, objdump and appimagetool on
# PATH. Run from any directory.
#
# cargo-zigbuild links against glibc $APPIMAGE_GLIBC (default 2.31: Debian 11,
# Ubuntu 20.04), so the AppImage also runs on Linux systems older than the build
# machine. The program loads its graphics libraries at run time.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
version="$(grep -m1 '^version' "$root/Cargo.toml" | cut -d'"' -f2)"
glibc="${APPIMAGE_GLIBC:-2.31}"
binary="$root/target/x86_64-unknown-linux-gnu/release/water-activity"
out="$root/target/appimage"
appdir="$out/AppDir"

# An explicit target directory: CARGO_TARGET_DIR or build.target-dir must not move
# the binary away from the path copied below.
cargo zigbuild --manifest-path "$root/Cargo.toml" --locked --release \
    --target "x86_64-unknown-linux-gnu.$glibc" --target-dir "$root/target"

# The newest glibc symbol version that the binary needs must not exceed the target.
needed="$(objdump -T "$binary" | grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/GLIBC_//' | sort -V | tail -n 1)"
if [[ "$(printf '%s\n%s\n' "$needed" "$glibc" | sort -V | tail -n 1)" != "$glibc" ]]; then
    echo "error: $binary needs glibc $needed, newer than $glibc" >&2
    exit 1
fi
echo "glibc needed: $needed (target $glibc)"

rm -rf "$appdir"
mkdir -p "$appdir/usr/bin" \
    "$appdir/usr/share/applications" \
    "$appdir/usr/share/icons/hicolor/256x256/apps" \
    "$appdir/usr/share/doc/water-activity"
install -m 755 "$binary" "$appdir/usr/bin/water-activity"
install -m 644 "$root/packaging/linux/water-activity.desktop" "$appdir/usr/share/applications/"
install -m 644 "$root/assets/icon-256.png" \
    "$appdir/usr/share/icons/hicolor/256x256/apps/water-activity.png"
install -m 644 "$root/assets/lucide/LICENSE" "$appdir/usr/share/doc/water-activity/LICENSE-lucide"
install -m 644 "$root/assets/fonts/OFL.txt" "$appdir/usr/share/doc/water-activity/LICENSE-noto-sans"
install -m 644 "$root/assets/README.md" "$appdir/usr/share/doc/water-activity/ASSETS.md"

ln -s usr/share/applications/water-activity.desktop "$appdir/water-activity.desktop"
ln -s usr/share/icons/hicolor/256x256/apps/water-activity.png "$appdir/water-activity.png"
ln -s usr/bin/water-activity "$appdir/AppRun"

image="$out/Water_Activity-$version-x86_64.AppImage"
rm -f "$image"
# appimagetool downloads the latest type-2 runtime unless APPIMAGE_RUNTIME names a
# local runtime file. Set it for a reproducible build.
runtime=()
if [[ -n "${APPIMAGE_RUNTIME:-}" ]]; then
    runtime=(--runtime-file "$APPIMAGE_RUNTIME")
fi
ARCH=x86_64 appimagetool --no-appstream "${runtime[@]}" "$appdir" "$image"
sha256sum "$image"
