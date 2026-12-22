# Building Water Activity

This page is for developers. To use the program, download it from the [README](README.md#download).

## Requirements

- [rustup](https://rustup.rs). `rust-toolchain.toml` pins Rust 1.93.1 with `rustfmt`, `clippy` and the `x86_64-pc-windows-gnu` target; rustup installs them on the first build.
- Linux: no system libraries are needed to build. The program loads the graphics and Wayland or X11 libraries at run time.
- Windows build from Linux: the MinGW-w64 cross compiler (`mingw-w64-gcc` on Arch Linux, `gcc-mingw-w64-x86-64` on Debian and Ubuntu). It also provides `x86_64-w64-mingw32-windres`, which embeds the icon.
- Linux AppImage: `zig` and `cargo-zigbuild` (both in the Arch Linux `extra` repository; elsewhere `cargo install cargo-zigbuild` and zig from ziglang.org), `objdump` (binutils) and `appimagetool`.

## Build and run

```
cargo run --locked                 # run the program
cargo build --locked --release     # target/release/water-activity
```

## Checks

```
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy --workspace --all-targets --locked --target x86_64-pc-windows-gnu -- -D warnings
```

The workflow `.github/workflows/ci.yml` runs these checks on GitHub for each push and pull request, and also runs the tests on Windows. The test suite needs no probe, no display and no user input. Serial tests use Linux pseudo-terminals and real replies captured from an HC2-AW-USB probe (`tests/fixtures/hc2-aw-usb/`). The poppler tests in `tests/pdf_export.rs` run when `pdfinfo`, `pdftotext` and `pdftoppm` are installed and are skipped otherwise.

## Release builds

Windows (cross-compiled on Linux):

```
cargo build --locked --release --target x86_64-pc-windows-gnu
```

The result is `target/x86_64-pc-windows-gnu/release/water-activity.exe`. It is a GUI program with the icon embedded and needs only Windows system DLLs. A native Windows build (MSVC toolchain) has not been tried.

Linux AppImage:

```
packaging/linux/build-appimage.sh
```

The script builds with `cargo zigbuild` against glibc 2.31 (Debian 11, Ubuntu 20.04), so the AppImage also runs on older Linux systems than the build machine. Set `APPIMAGE_GLIBC` for another version. The script stops if the binary needs a newer glibc than the target. It writes `target/appimage/Water_Activity-<version>-x86_64.AppImage`. `appimagetool` downloads the latest AppImage runtime unless `APPIMAGE_RUNTIME` names a local runtime file.

## Release files

```
packaging/release.sh
```

The script builds both release binaries with local paths remapped (so the binaries do not contain the build machine's user name or folders) and writes `target/release-files/` with `water-activity-windows-x86_64.exe`, `water-activity-linux-x86_64.AppImage` and `SHA256SUMS.txt`. The script stops with an error if a binary contains the path of your home directory. These file names are the ones the README download links expect in each GitHub release.

## Development tools

```
cargo run --example preview -- naming 1.25        # main window with a synthetic run; phases: idle, recording, naming, report, review, disconnected
cargo run --example read_probe -- [PORT] [COUNT]  # read the probe from the command line
cargo run --example sample_report -- out.pdf      # PDF of a synthetic run; or: out.pdf --from run.json
```

## Source layout

| Path | Content |
| --- | --- |
| `src/protocol.rs` | Request bytes, reply framing, checksum, decimal values and units |
| `src/device.rs` | Port discovery, the serial link, the polling worker |
| `src/d2xx.rs` | FTDI D2XX link on Windows, used when the probe has no COM port |
| `src/measurement.rs` | A run: samples, gaps, snapshots, the measurement workflow |
| `src/equilibrium.rs` | Drift fit and first-equilibrium detection |
| `src/plot.rs` | Axes, ticks, gap segments, zoom and the plot drawing |
| `src/report.rs`, `src/pdf.rs` | Report reading choice and the A4 PDF |
| `src/recovery.rs` | The recovery file of a live run and its replay |
| `src/clock.rs`, `src/awake.rs` | The suspended time, the sleep inhibitor |
| `src/crash.rs` | The log file for panics and warnings |
| `src/storage.rs` | JSON files ([format](docs/FILE-FORMAT.md)) and safe file writing |
| `src/app.rs`, `src/style.rs`, `src/display.rs`, `src/dialogs.rs` | The window, its style, value formatting, file choosers |
| `assets/` | Bundled Lucide icons and Noto Sans fonts with their licenses |
| `packaging/` | Icon source, Linux desktop entry and AppImage script, Windows icon |
