# ASCA: ASCII Cell Animation, format version 1.0

ASCA stores an animation as the character grid itself: for every frame, one glyph index
and two colours (foreground, background) for each cell. It stores no pixels. A renderer
draws each cell with a glyph from its own font, or reproduces the original picture
bit for bit using the optional embedded coverage atlas.

Reference writer and reader: `engine/native.py`. Reference Rust decoder and rasteriser:
`rust-reference/asca-reader` (checked against the Python reader: same content hash, same rasterised pixels).
Round-trip tests: `tools/test_native.py`. Inspection: `tools/asca_tool.py`.

## 1. Conventions

- All integers are little-endian. `uN` is an unsigned N-bit integer.
- Arithmetic on stored values is modulo 2^8 (colour and 1-byte glyph planes) or 2^16 (2-byte glyph planes).
- Cell index `c = row * cols + col`, row 0 at the top, col 0 at the left.
- Colours are 8-bit R, G, B, used as they are, with no colour conversion.
- Timing: frame `k` is shown at `t = k * fps_den / fps_num` seconds. The animation loops: after frame
  `frame_count - 1` comes frame 0 at the same spacing (frame `frame_count` would equal frame 0).
  This holds when the `LOOPS` flag is set.

## 2. File layout

```
offset 0      Header                      64 bytes
              GOP payloads                back to back, written in frame order
              Section bodies              META, GLYF, GIDX, then zero or more ATLS
section_table_offset
              Section table               section_count x 32 bytes
```

Readers locate everything through the header, so the order of the regions after the header
is not significant. Unknown section tags must be skipped.

### 2.1 Header (64 bytes)

| Offset | Type | Field | Meaning |
|---|---|---|---|
| 0 | u8[8] | magic | `89 41 53 43 41 0D 0A 1A` (`\x89ASCA\r\n\x1a`) |
| 8 | u16 | version_major | 1. Reject other majors. |
| 10 | u16 | version_minor | 0. Minor increases only add optional data. |
| 12 | u32 | flags | bit 0 `HIDDEN_FG_CARRIED`, bit 1 `LOOPS` (see below) |
| 16 | u16 | cols | grid width in cells |
| 18 | u16 | rows | grid height in cells |
| 20 | u32 | fps_num | frame rate numerator (120) |
| 24 | u32 | fps_den | frame rate denominator (1) |
| 28 | u32 | frame_count | total frames |
| 32 | u16 | gop_frames | frames per group of pictures (the last group may be shorter) |
| 34 | u8 | glyph_bytes | width of a glyph index: 1 or 2 |
| 35 | u8 | reserved | 0 |
| 36 | u16 | glyph_count | entries in the glyph table, at most 256 when `glyph_bytes` is 1 |
| 38 | u16 | blank_glyph | glyph index of the space character, or `0xFFFF` if there is none |
| 40 | u64 | section_table_offset | absolute file offset of the section table |
| 48 | u32 | section_count | entries in the section table |
| 52 | u32 | header_crc32 | CRC-32 (IEEE, as zlib) of header bytes 0 to 51 |
| 56 | u64 | reserved | 0 |

`HIDDEN_FG_CARRIED`: the writer replaced the foreground colour of every blank cell (cell whose glyph is
`blank_glyph`) with the value that cell had in the previous frame, so unseen colour changes cost no
bytes. A blank cell has zero glyph coverage, so its foreground is never visible and the rendered picture
is unchanged. A decoder needs no special handling. A renderer that wants the original, unseen
foreground cannot recover it.

### 2.2 Section table entry (32 bytes)

| Offset | Type | Field |
|---|---|---|
| 0 | u8[4] | tag, ASCII |
| 4 | u32 | codec: 0 stored as is, 1 zstd |
| 8 | u64 | offset, absolute |
| 16 | u64 | stored_len, bytes in the file |
| 24 | u64 | raw_len, bytes after decoding |

### 2.3 Sections

| Tag | Count | Codec | Content |
|---|---|---|---|
| `META` | 1 | 0 | UTF-8 JSON object. Informational, except `frame_sha256` and `frames`. |
| `GLYF` | 1 | 0 | `glyph_count` x u32: Unicode scalar value of each glyph. Index 0 is the space. |
| `GIDX` | 1 | 0 | GOP index, see 3.1. |
| `ATLS` | 0 or more | 1 | Coverage atlas for one output size, see 4. |

`META` keys written by the reference writer: `design`, `loop_seconds`, `generator`, `source_size`
(`[w, h]` the atlas was built for), `grid`, `frames`, and `frame_sha256`, the SHA-256 over every
decoded frame in order, where each frame contributes `glyph` (`glyph_bytes` wide per cell, little-endian),
then `fg` (3 bytes per cell, R G B), then `bg` (3 bytes per cell), all in cell order. Use it to check a
decoder.

## 3. Frame data

Frames are grouped into GOPs of `gop_frames` frames. Each GOP is decoded independently, so a
player can start at any GOP boundary and a loop restart needs nothing from the previous pass.

### 3.1 GOP index (`GIDX`), 32 bytes per GOP

| Offset | Type | Field |
|---|---|---|
| 0 | u32 | first_frame |
| 4 | u32 | frame_count (n) |
| 8 | u64 | offset, absolute, of the payload |
| 16 | u32 | stored_len |
| 20 | u32 | raw_len, always `n * cells * (glyph_bytes + 6)` |
| 24 | u8 | layout: 0 plane-major, 1 cell-major |
| 25 | u8 | codec: 0 stored, 1 zstd |
| 26 | u16 | reserved |
| 28 | u32 | crc32 of the stored payload bytes |

The index holds `section raw_len / 32` entries. GOPs are in frame order and cover all frames.

### 3.2 Payload

A zstd payload is one standard zstd frame (frame content size is present, window at most 2^27 bytes).
Decompressed it holds P byte planes, `P = glyph_bytes + 6`, in this order:

1. glyph, low byte
2. glyph, high byte (present only if `glyph_bytes` is 2)
3. fg R, 4. fg G, 5. fg B
6. bg R, 7. bg G, 8. bg B

Each plane holds one byte for every (frame, cell) pair of the GOP; with `n` frames and `cells = cols * rows`:

- layout 0, plane-major: `buf[(p * n + f) * cells + c]`
- layout 1, cell-major: `buf[(c * P + p) * n + f]`

(`p` = plane number counted from 0, `f` = frame within the GOP.) The writer builds both and keeps the
smaller; a decoder implements both.

### 3.3 Reconstruction

The planes hold temporal differences. For frame `f` within the GOP:

```
glyph[f][c] = glyph[f-1][c] + dglyph[f][c]     mod 2^(8*glyph_bytes)
fg[f][c][k] = fg[f-1][c][k] + dfg[f][c][k]     mod 256
bg[f][c][k] = bg[f-1][c][k] + dbg[f][c][k]     mod 256
```

where frame -1 is all zeros. The first frame of every GOP is therefore stored as plain values.
For a 2-byte glyph, `dglyph = low | (high << 8)` and the sum is taken at 16 bits.

A decoder needs `cells * (glyph_bytes + 6)` bytes of running state per picture and keeps nothing else.
Random access to frame `F` means decoding its GOP from the start up to `F`.

## 4. Rendering

### 4.1 Glyphs

The glyph table lists characters. Glyph colour is `fg`, cell background is `bg`. A renderer may draw
cells with any monospace font and scale; that is a re-interpretation. The rest of this section defines
the exact reproduction of the original pixels.

### 4.2 Atlas (`ATLS`)

Decoded body:

| Offset | Type | Field |
|---|---|---|
| 0 | u32 | out_w, picture width in pixels |
| 4 | u32 | out_h, picture height |
| 8 | u16 | cell_w, atlas cell width |
| 10 | u16 | cell_h, atlas cell height |
| 12 | u8[] | coverage: `glyph_count * cell_h * cell_w` bytes, glyph-major then row-major; 0 = background, 255 = full foreground |

A file may carry several atlases for different output sizes, or none. Without one, render at any size
using your own font.

### 4.3 Pixel rule for an atlas of size (W, H) = (out_w, out_h)

Cell edges (integers, `round` is round-half-to-even, computed exactly in integer arithmetic):

```
xs[i] = round(i * W / cols)   for i = 0 ..= cols
ys[j] = round(j * H / rows)   for j = 0 ..= rows
```

In integers: `q = i*W / cols; r = i*W % cols; xs = q + (2r > cols || (2r == cols && q odd) ? 1 : 0)`.

Pixel (x, y) lies in column `cx` with `xs[cx] <= x < xs[cx+1]` and row `cy` likewise. With
`u = x - xs[cx]` and `v = y - ys[cy]`, cell `c = cy*cols + cx`, glyph `g = glyph[c]`:

```
cov   = atlas[(g * cell_h + v) * cell_w + u]
out   = (fg * cov + bg * (255 - cov) + 127) / 255        per channel, integer division
```

Cells can be one pixel narrower or shorter than `cell_w x cell_h`; only the `u < width` and `v < height` part
of the atlas cell is read. This reproduces, bit for bit, the frames the pipeline handed to the video encoder. (The exported video itself
is H.264, lossy and 4:2:0, so it differs from this by compression noise.)

## 5. Writing and checking

Conventions of the reference writer (a reader must not depend on them):

- If the character set contains a space it is glyph 0 and `blank_glyph` is 0; otherwise `blank_glyph` is `0xFFFF`.
- `gop_frames` default 120 (one second at 120 fps). Larger groups compress slightly better, smaller groups seek faster.
- zstd level 19 and a window of `ceil(log2(raw_len))` bits, at most 27.
- Frames appear exactly once, in order; the last frame is not repeated as frame 0.

Reader checks: magic, major version, header CRC, each GOP CRC, `raw_len` against the formula above, and
the whole-animation `frame_sha256`.

## 6. Decoding steps for a renderer

1. Read the 64-byte header, validate magic, version, CRC. Seek to `section_table_offset`, read the table.
2. Load `GLYF`, `GIDX`, optionally `META` and the `ATLS` that matches the output size.
3. For GOP `k`: read `stored_len` bytes at `offset`, check CRC, zstd-decompress into `raw_len` bytes.
4. Un-permute by layout, then accumulate planes frame by frame as in 3.3.
5. For each frame, draw each cell with `glyph[c]`, `fg[c]`, `bg[c]`. Present at `fps_num / fps_den`.
6. At the end of the last GOP, start GOP 0 again.

A Rust sketch of steps 3 and 4 (the complete, tested version is `rust-reference/asca-reader/src/main.rs`):

```rust
let planes = glyph_bytes + 6;
let mut glyph = vec![0u16; cells];
let mut colour = vec![0u8; cells * 6];                  // fg RGB, bg RGB per cell
for f in 0..n {
    for c in 0..cells {
        let get = |p: usize| if layout == 0 { raw[(p * n + f) * cells + c] }
                             else            { raw[(c * planes + p) * n + f] };
        let d = if glyph_bytes == 1 { get(0) as u16 } else { get(0) as u16 | (get(1) as u16) << 8 };
        let mask = if glyph_bytes == 1 { 0xFF } else { 0xFFFF };
        glyph[c] = glyph[c].wrapping_add(d) & mask;         // mod 2^(8*glyph_bytes)
        for k in 0..6 { colour[c * 6 + k] = colour[c * 6 + k].wrapping_add(get(glyph_bytes + k)); }
    }
    // frame f is now complete: draw `glyph` and `colour`
}
```

The glyph sum is one 16-bit (or 8-bit) value: the low and high planes are the two bytes of a single
difference, so do not accumulate them as two independent bytes, and mask a 1-byte glyph back to 8 bits.

## 7. Versioning

Additive changes (new section tags, new `META` keys) raise `version_minor`. A change to header layout,
plane order, delta rule or pixel rule raises `version_major`.
