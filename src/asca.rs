//! Streaming ASCA 1.0 decoder: holds one decompressed GOP and one frame of cell state.
use std::{fs, io};

/// Frames reordered to plane-major at a time, so cell-major GOPs are not read with one cache miss per byte.
const BLOCK: usize = 16;

fn u16le(b: &[u8], o: usize) -> usize { u16::from_le_bytes(b[o..o + 2].try_into().unwrap()) as usize }
fn u32le(b: &[u8], o: usize) -> usize { u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as usize }
fn u64le(b: &[u8], o: usize) -> usize { u64::from_le_bytes(b[o..o + 8].try_into().unwrap()) as usize }

struct Gop { first: usize, n: usize, offset: usize, stored: usize, raw: usize, layout: u8, codec: u8 }

pub struct Atlas { pub w: usize, pub h: usize, pub cw: usize, pub ch: usize, pub glyphs: usize, pub cov: Vec<u8> }

pub struct Anim {
    data: Vec<u8>,
    gops: Vec<Gop>,
    pub cols: usize,
    pub rows: usize,
    pub fps: f64,
    pub frames: usize,
    glyph_bytes: usize,
    zstd: zstd::bulk::Decompressor<'static>,
    raw: Vec<u8>,
    block: Vec<u8>, // [plane][BLOCK frames][cells]
    gop: usize,
    next: usize, // next frame within the GOP to apply
    /// Glyph index per cell as (low, high) bytes.
    pub glyph: Vec<u8>,
    pub fg: Vec<u8>,
    pub bg: Vec<u8>,
}

fn invalid(msg: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, msg) }

impl Anim {
    pub fn open(path: impl AsRef<std::path::Path>) -> io::Result<(Self, Atlas)> {
        let data = fs::read(path)?;
        if data.len() < 64 || &data[..8] != b"\x89ASCA\r\n\x1a" || u16le(&data, 8) != 1 {
            return Err(invalid("not an ASCA 1.x file"));
        }
        let (cols, rows, glyphs) = (u16le(&data, 16), u16le(&data, 18), u16le(&data, 36));
        let (fps_num, fps_den, frames) = (u32le(&data, 20), u32le(&data, 24), u32le(&data, 28));
        let glyph_bytes = data[34] as usize;
        let (table, sections) = (u64le(&data, 40), u32le(&data, 48));
        let (mut gops, mut atlas) = (Vec::new(), None);
        let mut zstd = zstd::bulk::Decompressor::new()?;
        for k in 0..sections {
            let e = &data[table + 32 * k..table + 32 * (k + 1)];
            let (codec, off, stored, raw) = (u32le(e, 4), u64le(e, 8), u64le(e, 16), u64le(e, 24));
            let body = &data[off..off + stored];
            match &e[..4] {
                b"GIDX" => gops = body.chunks_exact(32).map(|g| Gop {
                    first: u32le(g, 0), n: u32le(g, 4), offset: u64le(g, 8), stored: u32le(g, 16),
                    raw: u32le(g, 20), layout: g[24], codec: g[25],
                }).collect(),
                b"ATLS" if atlas.is_none() => {
                    let b = if codec == 1 { zstd.decompress(body, raw)? } else { body.to_vec() };
                    let (w, h, cw, ch) = (u32le(&b, 0), u32le(&b, 4), u16le(&b, 8), u16le(&b, 10));
                    if b.len() != 12 + glyphs * cw * ch { return Err(invalid("bad atlas size")); }
                    atlas = Some(Atlas { w, h, cw, ch, glyphs, cov: b[12..].to_vec() });
                }
                _ => {}
            }
        }
        let atlas = atlas.ok_or_else(|| invalid("file has no atlas"))?;
        let cells = cols * rows;
        if gops.is_empty() || frames == 0 || fps_num == 0 || fps_den == 0 || !(1..=2).contains(&glyph_bytes)
            || gops.iter().any(|g| g.raw != g.n * cells * (glyph_bytes + 6)) {
            return Err(invalid("bad header or GOP index"));
        }
        let largest = gops.iter().map(|g| g.raw).max().unwrap();
        Ok((Anim {
            data, gops, cols, rows, fps: fps_num as f64 / fps_den as f64, frames, glyph_bytes, zstd,
            raw: Vec::with_capacity(largest), gop: usize::MAX, next: 0, block: vec![0; BLOCK * cells * (glyph_bytes + 6)],
            glyph: vec![0; cells * 2], fg: vec![0; cells * 3], bg: vec![0; cells * 3],
        }, atlas))
    }

    /// Bring `glyph`, `fg` and `bg` to `frame`.
    pub fn seek(&mut self, frame: usize) -> io::Result<()> {
        let k = self.gops.partition_point(|g| g.first <= frame) - 1;
        let local = frame - self.gops[k].first;
        if k != self.gop || local + 1 < self.next {
            let g = &self.gops[k];
            let body = &self.data[g.offset..g.offset + g.stored];
            self.raw.clear();
            if g.codec == 1 {
                self.zstd.decompress_to_buffer(body, &mut self.raw)?;
            } else {
                self.raw.extend_from_slice(body);
            }
            if self.raw.len() != g.raw { return Err(invalid("short GOP")); }
            self.glyph.fill(0);
            self.fg.fill(0);
            self.bg.fill(0);
            (self.gop, self.next) = (k, 0);
        }
        while self.next <= local {
            self.apply(self.next);
            self.next += 1;
        }
        Ok(())
    }

    fn load_block(&mut self, start: usize) {
        let g = &self.gops[self.gop];
        let (n, cells, planes) = (g.n, self.cols * self.rows, self.glyph_bytes + 6);
        let len = BLOCK.min(n - start);
        if g.layout == 0 {
            for p in 0..planes {
                let src = &self.raw[(p * n + start) * cells..][..len * cells];
                self.block[p * BLOCK * cells..][..len * cells].copy_from_slice(src);
            }
        } else {
            for c in 0..cells {
                for p in 0..planes {
                    for (j, &v) in self.raw[(c * planes + p) * n + start..][..len].iter().enumerate() {
                        self.block[(p * BLOCK + j) * cells + c] = v;
                    }
                }
            }
        }
    }

    fn apply(&mut self, f: usize) {
        if f % BLOCK == 0 { self.load_block(f); } // frames of a GOP are always applied in order from 0
        let (gb, cells) = (self.glyph_bytes, self.cols * self.rows);
        let block = &self.block;
        let plane = |p: usize| &block[(p * BLOCK + f % BLOCK) * cells..][..cells];
        let high = (gb == 2).then(|| plane(1));
        for (c, (g, &low)) in self.glyph.chunks_exact_mut(2).zip(plane(0)).enumerate() {
            match high {
                Some(h) => g.copy_from_slice(&u16::from_le_bytes([g[0], g[1]]).wrapping_add(u16::from_le_bytes([low, h[c]])).to_le_bytes()),
                None => g[0] = g[0].wrapping_add(low),
            }
        }
        for (dst, first) in [(&mut self.fg, gb), (&mut self.bg, gb + 3)] {
            let (r, g, b) = (plane(first), plane(first + 1), plane(first + 2));
            for (((d, r), g), b) in dst.chunks_exact_mut(3).zip(r).zip(g).zip(b) {
                d[0] = d[0].wrapping_add(*r);
                d[1] = d[1].wrapping_add(*g);
                d[2] = d[2].wrapping_add(*b);
            }
        }
    }
}
