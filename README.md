<div align="center">

<img src="docs/icon.png" width="88" alt="" />

# RustSnip

A screen snipper for Windows on Win+Shift+S and Print Screen, with a history, an editor and pins.

![version](https://img.shields.io/badge/version-2.0.0-ff8c00?style=flat-square)

![Rust](https://img.shields.io/badge/Rust-000000?logo=rust&logoColor=white&style=flat-square)
![Windows 10 and 11](https://img.shields.io/badge/Windows-10_and_11-0078d4?style=flat-square)
![Direct3D 11](https://img.shields.io/badge/Direct3D-11-555555?style=flat-square)

[How it works](#how-it-works) | [Quick start](#quick-start) | [Development](#development) | [Configuration](#configuration) | [Folders](#folders) | [License](#license)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/history-dark.png" />
  <img src="docs/screenshots/history-light.png" alt="The history window with a day of snips" />
</picture>

</div>

## How it works

1. Win+Shift+S or Print Screen freezes the screen under an overlay, one window per monitor. A keyboard hook on its own thread sees the shortcut before Explorer does, so a hung Explorer can't hold up a snip.
2. Drag an area, or click a window or a monitor. The modes are rectangle, freeform, window and full screen, and in window and full screen mode a drag still snips just the area dragged. A magnifier shows the pixels and the colour under the mouse, guide lines cross at the hot spot, and a label gives the size.
3. The snip is on the clipboard right away: a PNG for apps that keep transparency, a bitmap for the rest, and the file itself when paste as file is on.
4. A card in the corner shows the snip, with edit, pin, copy text, save as and delete, and show in folder once it's saved. It leaves after 6 seconds.

<p align="center">
  <img src="docs/screenshots/snipping.png" alt="Dragging an area over two windows, with the size label and the magnifier" />
</p>

<p align="center">
  <img src="docs/screenshots/editor.png" width="53%" alt="The editor with a box, an arrow, a step number and a highlight" />
  <img src="docs/screenshots/after-a-snip.png" width="42%" alt="The card after a snip, with its actions" />
</p>

- **History**: every snip is kept as a PNG with a thumbnail, searchable by app, window title, text or date. 500 snips or 60 days by default.
- **Editor**: pen, highlighter, arrows, lines, boxes, ellipses, text, numbered steps, pixelate, crop and an eraser, with undo. Open in another app hands the snip to Paint, or to an app you pick.
- **Borders**: a frame around every snip in a color, a gradient, a picture, or a pattern of dots, squares, stripes or your own logo. Width, rounded corners and a shadow go with any of them, and Settings > Border shows the result on a sample as you change it.
- **Any color**: the rainbow dot after the swatches, in the editor and in every color setting, opens a picker with a saturation and brightness field, a hue bar and a hex field. Its eyedropper takes a color from anywhere on the screen.
- **Pins**: a snip floating above every window. Drag it, scroll to zoom, Ctrl+scroll to fade, double click to close. Pins stay out of new snips and screen recordings.
- **Copy text** (Win+Shift+T) reads text with the OCR engine built into Windows. It needs an OCR language installed in Windows.
- **Delay**: 3, 5 or 10 seconds from the capture bar, for menus and hover states. The shortcut again snips right away.
- Encoding, saving and text recognition run off the UI thread. Windows draw with Direct3D 11 and Direct2D through DirectComposition, which is what lets the glass show what's behind them.

## Quick start

Download `RustSnip.exe` from the [latest release](https://github.com/bloker0000/RustSnip/releases/latest) and run it: a 1.4 MB exe for Windows 10 or 11, nothing to install. It isn't signed, so SmartScreen may warn the first time; More info, then Run anyway starts it.

To build it yourself, with Rust (stable, MSVC):

```sh
cargo build --release
target\release\RustSnip.exe
```

It runs in the tray, and the first start shows a card with the shortcut. Starting it again opens the settings, and `--snip`, `--text`, `--history`, `--settings` and `--quit` pass that on to the running one.

Start with Windows is on by default and starts the exe from where it is. Move the exe and it takes that over the next time it starts; `%LOCALAPPDATA%\RustSnip` is a good place to keep it.

To remove it, Remove RustSnip under Settings > About deletes its history, settings, log and startup entry, quits, and shows the exe to delete. Snips saved to a folder stay.

## Development

```sh
cargo fmt                                  # rustfmt.toml: 120 columns
cargo clippy --release
cargo clippy --release --features preview
cargo run --release --features preview -- --preview shots
```

The preview build renders every window offscreen over a made-up desktop and saves each one as a PNG in `shots`, which it empties first: the overlay, the card, the history, every settings page, the editor, a pin, the tray menu and the countdown, in dark and light. Nothing shows on screen, and your shortcuts, clipboard and settings stay untouched: it keeps its own data in `shots\data`.

## Configuration

Every setting is in the settings window, with a search. They're saved to `%LOCALAPPDATA%\RustSnip\settings.toml`, and edits to that file are picked up while the app runs. A missing key falls back to its default, a value out of range is clamped, and a file that doesn't read is kept as `settings.broken.toml` while the defaults take over.

| Page | Keys |
| --- | --- |
| General | `run_at_startup`, `tray_icon`, `sound`, `exclude_from_capture`, `pin_opacity`, `pin_shadow` |
| Shortcuts | `key_snip`, `print_screen`, `key_full_screen`, `key_window`, `key_repeat`, `key_text`, `key_color`, `key_history`, `key_pin_clipboard` |
| Snipping | `mode`, `remember_mode`, `delay`, `include_cursor`, `detect_windows`, `snap_edges`, `adjust_before_capture`, `full_screen_scope`, `window_method`, `magnifier`, `magnifier_zoom`, `crosshair`, `size_label`, `dim` |
| After a snip | `copy`, `preview`, `preview_seconds`, `preview_corner`, `thumbnail_click`, `open_editor`, `clipboard_file`, `scale_to_100` |
| Border | `border`, `border_style`, `border_width`, `border_color`, `border_second_color`, `border_gradient_angle`, `border_image`, `border_pattern`, `border_pattern_size`, `border_pattern_gap`, `border_pattern_tilt`, `border_pattern_opacity`, `border_pattern_stagger`, `border_radius`, `border_shadow` |
| Saving | `auto_save`, `save_directory`, `file_name`, `format`, `jpeg_quality`, `png_level`, `month_folders` |
| History | `history`, `history_limit`, `history_days` |
| Appearance | `theme`, `accent`, `glass_frost`, `glass_tint`, `glass_refraction`, `glass_saturation`, `glass_live`, `glass_refresh_milliseconds`, `reduce_transparency`, `animations`, `animation_speed` |
| Editor | `editor_color`, `editor_width`, `editor_font_size`, `external_editor`, `editor_close_on_copy` |
| Text recognition | `ocr_language`, `ocr_line_breaks` |

- Shortcuts are written out, like `"Win+Shift+S"`; an empty one is off.
- Choices are lowercase with dashes: `mode = "full-screen"`, `format = "jpeg"`, `preview_corner = "top-left"`, `border_style = "pattern"`.
- Border sizes are pixels of the snip. `border_color` fills a solid border, starts a gradient and sits behind a pattern; `border_second_color` ends the gradient and colors the dots, squares or stripes. `border_image` is the picture, or the logo when `border_pattern = "image"`.
- Older files still load: `save_dir`, `thumb_click` and `glass_refresh_ms` are read as their new names, and the first version's `config.txt` is carried over once.

`file_name` (default `Snip {date} {time}`) takes these:

| Placeholder | Becomes |
| --- | --- |
| `{date}`, `{time}` | `2026-12-15`, `14.05.09` |
| `{yyyy}` `{MM}` `{dd}` `{HH}` `{mm}` `{ss}` | the parts on their own |
| `{app}` | the app the snip came from, `Desktop` when there's none |
| `{title}` | the window title |
| `{w}`, `{h}` | the size in pixels |

## Folders

| Folder | What's in it |
| --- | --- |
| `src` | `app.rs` runs the loop and owns every window, one file per window: `overlay`, `toast`, `editor`, `gallery` (the history), `settings_ui`, `pin`, `tray` |
| `src/graphics` | the painter, textures, text, swap chains and `shaders.hlsl` |
| `src/ui` | the immediate mode toolkit: widgets, springs, the theme |
| `assets` | `rustsnip.ico`, which `build.rs` puts in the exe as its icon |
| `docs` | the icon and screenshots in this readme |
| `%LOCALAPPDATA%\RustSnip` | `settings.toml`, `rustsnip.log` and `history`, one folder per month |
| `Pictures\Screenshots` | where auto save puts snips, unless another folder is set |

## License

MIT, see [LICENSE](LICENSE).

## Third-party code

The glass shader, the glass look and the lens motion are ported from [rustyfiles](https://github.com/gelenmedya/rustyfiles) (MIT), which takes its optical model from amazing-glass (MIT). See [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).
