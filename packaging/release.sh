#!/usr/bin/env bash
# Builds the release files into target/release-files/:
#   water-activity-windows-x86_64.exe, water-activity-linux-x86_64.AppImage, SHA256SUMS.txt
# Local paths (Cargo home, rustup home, this folder) are remapped, so the binaries do
# not contain the build machine's user name or folder layout.
# Needs everything that BUILDING.md lists for the Windows build and the AppImage.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
rustup_home="${RUSTUP_HOME:-$HOME/.rustup}"
# The encoded form separates the arguments with 0x1f, so a path can contain spaces.
# Cargo prefers it to RUSTFLAGS.
printf -v CARGO_ENCODED_RUSTFLAGS '%s\x1f%s\x1f%s' \
    "--remap-path-prefix=$cargo_home=/cargo" \
    "--remap-path-prefix=$rustup_home=/rustup" \
    "--remap-path-prefix=$root=/water-activity"
export CARGO_ENCODED_RUSTFLAGS

version="$(grep -m1 '^version' "$root/Cargo.toml" | cut -d'"' -f2)"
out="$root/target/release-files"

# Both builds name the target directory, so CARGO_TARGET_DIR or build.target-dir
# cannot leave older binaries at the paths copied below.
cargo build --manifest-path "$root/Cargo.toml" --locked --release --target x86_64-pc-windows-gnu --target-dir "$root/target"
"$root/packaging/linux/build-appimage.sh"

rm -rf "$out"
mkdir -p "$out"
cp "$root/target/x86_64-pc-windows-gnu/release/water-activity.exe" "$out/water-activity-windows-x86_64.exe"
cp "$root/target/appimage/Water_Activity-$version-x86_64.AppImage" "$out/water-activity-linux-x86_64.AppImage"
chmod +x "$out/water-activity-linux-x86_64.AppImage"
(cd "$out" && sha256sum water-activity-windows-x86_64.exe water-activity-linux-x86_64.AppImage > SHA256SUMS.txt)

for file in "$out/water-activity-windows-x86_64.exe" "$root/target/x86_64-unknown-linux-gnu/release/water-activity"; do
    # grep reads the file itself: in a pipe, grep -q can end the producer early and
    # pipefail then reports a failure for a match.
    if grep -q -a -F "$HOME" "$file"; then
        echo "error: $file contains the local path $HOME" >&2
        rm -rf "$out"
        exit 1
    fi
done
cat "$out/SHA256SUMS.txt"
