//! Reference ASCA decoder: follows docs/ASCA-FORMAT.md and nothing else.
//!
//!   asca-reader FILE                      decode every frame, check CRCs and the content hash
//!   asca-reader FILE FRAME [out.ppm]      also rasterise one frame with the embedded atlas, print its SHA-256
use sha2::{Digest, Sha256};
use std::{env, fs, process};

fn u16le(b: &[u8], o: usize) -> u16 { u16::from_le_bytes(b[o..o + 2].try_into().unwrap()) }
fn u32le(b: &[u8], o: usize) -> u32 { u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) }
fn u64le(b: &[u8], o: usize) -> u64 { u64::from_le_bytes(b[o..o + 8].try_into().unwrap()) }

struct Header { cols: usize, rows: usize, fps_num: u32, fps_den: u32, frames: usize, glyph_bytes: usize, glyphs: usize }
struct Gop { first: usize, n: usize, offset: usize, stored: usize, raw: usize, layout: u8, codec: u8, crc: u32 }
struct Atlas { w: usize, h: usize, cw: usize, ch: usize, cov: Vec<u8> }

fn section_body(data: &[u8], entry: &[u8]) -> Vec<u8> {
    let (codec, off, stored, raw) = (u32le(entry, 4), u64le(entry, 8) as usize, u64le(entry, 16) as usize, u64le(entry, 24) as usize);
    let body = &data[off..off + stored];
    if codec == 1 { zstd::bulk::decompress(body, raw).expect("zstd section") } else { body.to_vec() }
}

/// round(i * total / parts), halves to even, in integers (spec 4.3)
fn edge(i: usize, total: usize, parts: usize) -> usize {
    let (q, r) = ((i * total) / parts, (i * total) % parts);
    q + usize::from(2 * r > parts || (2 * r == parts && q % 2 == 1))
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 { eprintln!("usage: asca-reader FILE [FRAME [out.ppm]]"); process::exit(2); }
    let data = fs::read(&args[1]).expect("read file");
    assert_eq!(&data[0..8], b"\x89ASCA\r\n\x1a", "bad magic");
    assert_eq!(u16le(&data, 8), 1, "unsupported major version");
    assert_eq!(crc32fast::hash(&data[0..52]), u32le(&data, 52), "header crc");
    let h = Header {
        cols: u16le(&data, 16) as usize, rows: u16le(&data, 18) as usize,
        fps_num: u32le(&data, 20), fps_den: u32le(&data, 24), frames: u32le(&data, 28) as usize,
        glyph_bytes: data[34] as usize, glyphs: u16le(&data, 36) as usize,
    };
    let (table_at, n_sections) = (u64le(&data, 40) as usize, u32le(&data, 48) as usize);
    let cells = h.cols * h.rows;
    let planes = h.glyph_bytes + 6;

    let (mut meta, mut gidx, mut atlases) = (serde_json::Value::Null, Vec::new(), Vec::new());
    for k in 0..n_sections {
        let e = &data[table_at + 32 * k..table_at + 32 * (k + 1)];
        match &e[0..4] {
            b"META" => meta = serde_json::from_slice(&section_body(&data, e)).expect("meta json"),
            b"GIDX" => gidx = section_body(&data, e),
            b"ATLS" => {
                let b = section_body(&data, e);
                let (w, hh, cw, ch) = (u32le(&b, 0) as usize, u32le(&b, 4) as usize, u16le(&b, 8) as usize, u16le(&b, 10) as usize);
                assert_eq!(b.len(), 12 + h.glyphs * ch * cw);
                atlases.push(Atlas { w, h: hh, cw, ch, cov: b[12..].to_vec() });
            }
            _ => {}                                        // GLYF is not needed to rasterise; unknown tags are skipped
        }
    }
    let gops: Vec<Gop> = (0..gidx.len() / 32).map(|k| {
        let g = &gidx[k * 32..(k + 1) * 32];
        Gop { first: u32le(g, 0) as usize, n: u32le(g, 4) as usize, offset: u64le(g, 8) as usize, stored: u32le(g, 16) as usize,
              raw: u32le(g, 20) as usize, layout: g[24], codec: g[25], crc: u32le(g, 28) }
    }).collect();

    let want_frame: Option<usize> = args.get(2).map(|s| s.parse().expect("frame number"));
    let mut sha = Sha256::new();
    let mut shown: Option<(Vec<u16>, Vec<u8>, Vec<u8>)> = None;
    let mut total = 0usize;
    for g in &gops {
        assert_eq!(g.first, total);
        let body = &data[g.offset..g.offset + g.stored];
        assert_eq!(crc32fast::hash(body), g.crc, "gop crc");
        assert_eq!(g.raw, g.n * cells * planes);
        let raw = if g.codec == 1 { zstd::bulk::decompress(body, g.raw).expect("zstd gop") } else { body.to_vec() };
        // Accumulate frame by frame: glyphs as one 16-bit running sum, colours as byte sums.
        let mut glyph = vec![0u16; cells];
        let mut fgbg = vec![0u8; cells * 6];
        for f in 0..g.n {
            for c in 0..cells {
                let get = |p: usize| if g.layout == 0 { raw[(p * g.n + f) * cells + c] } else { raw[(c * planes + p) * g.n + f] };
                let d = if h.glyph_bytes == 1 { get(0) as u16 } else { get(0) as u16 | ((get(1) as u16) << 8) };
                glyph[c] = glyph[c].wrapping_add(d) & if h.glyph_bytes == 1 { 0xFF } else { 0xFFFF };   // mod 2^(8*glyph_bytes)
                for k in 0..6 { fgbg[c * 6 + k] = fgbg[c * 6 + k].wrapping_add(get(h.glyph_bytes + k)); }
            }
            // content hash: glyph (glyph_bytes LE) then fg RGB then bg RGB, each over all cells
            let mut gbuf = Vec::with_capacity(cells * h.glyph_bytes);
            for &v in &glyph { gbuf.extend_from_slice(&v.to_le_bytes()[..h.glyph_bytes]); }
            sha.update(&gbuf);
            let (mut fg, mut bg) = (Vec::with_capacity(cells * 3), Vec::with_capacity(cells * 3));
            for c in 0..cells { fg.extend_from_slice(&fgbg[c * 6..c * 6 + 3]); bg.extend_from_slice(&fgbg[c * 6 + 3..c * 6 + 6]); }
            sha.update(&fg);
            sha.update(&bg);
            if want_frame == Some(g.first + f) { shown = Some((glyph.clone(), fg, bg)); }
            total += 1;
        }
    }
    let got = format!("{:x}", sha.finalize());
    let ok = total == h.frames && meta["frame_sha256"].as_str() == Some(got.as_str());
    println!("{}: {}x{} cells, {} frames @ {}/{} fps, {} GOPs, content hash {}", args[1], h.cols, h.rows, total, h.fps_num, h.fps_den,
             gops.len(), if ok { "MATCHES" } else { "DIFFERS" });
    if !ok { process::exit(1); }

    if let (Some(fr), Some((glyph, fg, bg))) = (want_frame, shown) {
        let a = atlases.first().expect("file has no atlas");
        let xs: Vec<usize> = (0..=h.cols).map(|i| edge(i, a.w, h.cols)).collect();
        let ys: Vec<usize> = (0..=h.rows).map(|j| edge(j, a.h, h.rows)).collect();
        let mut img = vec![0u8; a.w * a.h * 3];
        for cy in 0..h.rows { for cx in 0..h.cols {
            let c = cy * h.cols + cx;
            for y in ys[cy]..ys[cy + 1] { for x in xs[cx]..xs[cx + 1] {
                let (u, v) = (x - xs[cx], y - ys[cy]);
                let cov = a.cov[(glyph[c] as usize * a.ch + v) * a.cw + u] as u32;
                for k in 0..3 {
                    img[(y * a.w + x) * 3 + k] = ((fg[c * 3 + k] as u32 * cov + bg[c * 3 + k] as u32 * (255 - cov) + 127) / 255) as u8;
                }
            }}
        }}
        println!("frame {} rasterised {}x{} sha256 {:x}", fr, a.w, a.h, Sha256::digest(&img));
        if let Some(path) = args.get(3) {
            let mut ppm = format!("P6\n{} {}\n255\n", a.w, a.h).into_bytes();
            ppm.extend_from_slice(&img);
            fs::write(path, ppm).expect("write ppm");
        }
    }
}
