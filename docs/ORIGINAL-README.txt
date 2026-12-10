ASCII wallpapers: native animation data (.asca), 2880x1800 @ 120 fps

animations/   spectral-bloom-120fps.asca, purple-blinking-iris-120fps.asca
docs/         ASCA-FORMAT.md, the byte-level format specification
rust-reference/asca-reader/   Rust decoder + rasteriser (follows the spec)
python/       engine/native.py (reference writer/reader), tools/asca_tool.py

Arch Linux
  sudo pacman -S --needed base-devel rust            # base-devel: the zstd crate compiles C
  cd rust-reference/asca-reader && cargo build --release
  ./target/release/asca-reader ../../animations/spectral-bloom-120fps.asca            # decode + verify hash
  ./target/release/asca-reader ../../animations/spectral-bloom-120fps.asca 300 f.ppm  # rasterise frame 300

Python tools (optional)
  sudo pacman -S --needed python-numpy python-pillow python-zstandard
  cd python && python tools/asca_tool.py info ../animations/spectral-bloom-120fps.asca

Rendering needs no fonts: each file embeds a glyph coverage atlas for 2880x1800.
