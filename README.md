# asca-wallpaper

GPU-rendered ASCII wallpapers for Wayland. The player streams ASCA character-grid
animations through OpenGL ES. The GTK 3 control app switches animations and caps
playback at 30, 60, or 90 FPS.

## Build and run

Use stable Rust, a C toolchain, `pkg-config`, and the Wayland, EGL, and systemd
development libraries. The controller also needs GTK 3 development libraries. Playback needs a
Wayland compositor with layer shell and viewporter support, such as Niri, and an
OpenGL ES 3 driver.

```sh
cargo build --locked --release --features settings-ui
./target/release/asca-wallpaper --fps 60 animations/spectral-bloom-120fps.asca
```

To render a single frame from your Wayland session:

```sh
./target/release/asca-wallpaper --dump 300 frame.ppm animations/spectral-bloom-120fps.asca
```

The buffer is the file's atlas size (2880x1800), mapped to the logical screen size, so it is
pixel exact on a 2880x1800 panel at any scale. Other aspect ratios are stretched.
Shows on one output, chosen by the compositor.

When the system power profile is **Power Saver**, playback freezes on the current
frame and resumes when you switch profiles. Launching in Power Saver shows the
first frame. The player listens for profile changes on D-Bus.

## Desktop settings

Use a systemd-managed Wayland session and make `~/.local/bin` available on your
session `PATH`.

```sh
install -d ~/.local/bin ~/.config/systemd/user ~/.local/share/applications \
  "${XDG_DATA_HOME:-$HOME/.local/share}/asca-wallpaper"
install -m 755 target/release/asca-wallpaper target/release/asca-wallpaper-settings \
  integration/asca-wallpaper-rescan ~/.local/bin/
install -m 644 integration/asca-wallpaper-settings.desktop ~/.local/share/applications/
install -m 644 integration/asca-wallpaper.service ~/.config/systemd/user/
cp -n animations/*.asca "${XDG_DATA_HOME:-$HOME/.local/share}/asca-wallpaper/"
systemctl --user daemon-reload
systemctl --user enable --now asca-wallpaper.service
```

Open **ASCII Wallpaper** from the app launcher. The controller picks an animation and
a 30, 60, or 90 FPS cap. Apply saves the selection and restarts the player. Closing the
window frees the controller's memory while the wallpaper keeps playing.

## Noctalia accents

With Noctalia v5, use its Wallpaper palette source and disable its own wallpaper surface:

    noctalia msg config-set wallpaper.enabled false
    noctalia msg color-scheme-set wallpaper faithful

After the player starts, the service supplies Noctalia with a cached image made from
four frames spread across the selected animation. Noctalia generates the palette with
the selected wallpaper scheme and applies its configured templates, including Niri
colours if the Niri template is enabled. The sample stays the same throughout the loop
and across changes to the FPS cap. `asca-wallpaper --color-sample FILE.asca` prints its
path, and `asca-wallpaper --sync-colors` resends the current selection when needed.

Opening the settings window also runs `asca-wallpaper-rescan` in the background.
The script scans the animation library and caches the colour sample and Faithful
dark/light palette for each new or changed `.asca` file. When every file is cached,
it leaves the cache and current desktop theme untouched. Run `asca-wallpaper-rescan`
directly to refresh the cache without opening the window.

## ASCA tools and originals

| Path | Contents |
| --- | --- |
| `animations/` | Five native `.asca` animations at 120 FPS |
| `media/` | The five original 120 FPS MP4s and the 30 FPS variants |
| `rust-reference/asca-reader/` | Standalone Rust decoder, checksum verifier, and frame rasteriser |
| `python/` | ASCA encoder and decoder library, inspection tools, and FFmpeg helper |
| [`converter/`](converter/) | Location and publishing instructions for the standalone converter |
| `docs/ASCA-FORMAT.md` | Byte-level format specification |
| `archive/` | The original two-animation ZIP, preserved intact |
| `references/` | Original visual reference screenshots |

```sh
cargo run --locked --release --manifest-path rust-reference/asca-reader/Cargo.toml \
  -- animations/spectral-bloom-120fps.asca
python3 -m venv .venv
.venv/bin/pip install -r python/requirements.txt
.venv/bin/python python/tools/asca_tool.py info animations/spectral-bloom-120fps.asca
```

The Python tool also supports `verify`, `png`, and `compare`. `compare` needs
FFmpeg. The `NativeWriter` encoder in `python/engine/native.py` accepts glyph IDs,
foreground and background RGB grids, and an optional glyph coverage atlas. See the
format specification for the inputs and the embedded atlas needed by the wallpaper
player. The MP4 files are rendered reference videos.

## Private GitHub import

To publish a separate private copy, use an authenticated GitHub CLI account from a
checkout without an `origin` remote:

```sh
gh repo create my-asca-wallpaper --private --source=. --remote=origin --push
```
