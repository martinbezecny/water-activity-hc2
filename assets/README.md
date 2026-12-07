# Bundled assets

The program embeds these files with `include_bytes!` and `include_str!` (`src/style.rs`). Keep each license file beside its assets.

## Lucide icons (`lucide/`)

- Source: npm package `lucide-static` 1.88.0, `https://registry.npmjs.org/lucide-static/-/lucide-static-1.88.0.tgz`, integrity `sha512-/E43zb8yw9O9PKXZQjH9lxf/5Bqq5FhRgVx23y+b+WlHhLsMxjUMo6N59L6A18DVjBx31GRGek303JI4Ia+/2A==` (checked after download on 2026-12-07).
- Files: `icons/<name>.svg` copied unchanged for usb, folder-open, save, file-text, circle-check, circle-alert, circle-x, play, check, hourglass, minus, plus and x.
- License: ISC, with the MIT license for icons derived from Feather (`lucide/LICENSE`, copied unchanged from the package).
- At run time `src/style.rs` replaces `currentColor` with white and tints the image. The files on disk are not modified.

## Noto Sans (`fonts/`)

- Source: Arch Linux package `noto-fonts` 1:2026.12.01-1, files `/usr/share/fonts/noto/NotoSans-Regular.ttf` and `NotoSans-Bold.ttf`, font version 2.015.
- License: SIL Open Font License 1.1 (`fonts/OFL.txt`, from `https://github.com/notofonts/latin-greek-cyrillic/blob/main/OFL.txt`). The license statement is also in each font's name table.
- Reason: Latin diacritics, the degree sign and tabular digits for the readouts. `tests/main_window.rs` checks that the bold digits have equal widths. The PDF report embeds subsets of the same files.

## Application icon

- `packaging/icon.svg` is the project's own artwork (white "Aw" in Noto Sans Bold on #DA0511).
- `assets/icon-256.png` (window icon) and `packaging/windows/icon.ico` (Windows executable) are rendered from it with ImageMagick:

  ```
  magick -background none packaging/icon.svg -define icon:auto-resize=256,64,48,32,24,16 packaging/windows/icon.ico
  magick -background none packaging/icon.svg -resize 256x256 -strip assets/icon-256.png
  ```

  Rendering needs Noto Sans installed.
