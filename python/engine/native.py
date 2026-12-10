"""Native animation container (.asca): the character grid itself, not pixels.

Stores, per frame, one glyph index plus a foreground and a background colour for
every cell of the grid, as zstd-compressed temporal deltas in independent
groups of pictures. A renderer rebuilds the picture from the glyph table (and,
optionally, an embedded coverage atlas). The byte-level specification is in
docs/ASCA-FORMAT.md; this file is its reference writer and reader.
"""
import hashlib
import json
import math
import struct
import zlib
from concurrent.futures import ThreadPoolExecutor

import numpy as np
import zstandard as zstd

MAGIC = b"\x89ASCA\r\n\x1a"
VERSION = (1, 0)
HEADER = struct.Struct("<8sHHIHHIIIHBBHHQIIQ")      # 64 bytes
SECTION = struct.Struct("<4sIQQQ")                   # 32 bytes
GOP_ENTRY = struct.Struct("<IIQIIBBHI")              # 32 bytes
ATLAS_HEAD = struct.Struct("<IIHH")                  # 12 bytes

FLAG_HIDDEN_FG_CARRIED = 1
FLAG_LOOPS = 2
CODEC_RAW, CODEC_ZSTD = 0, 1
LAYOUT_PLANE, LAYOUT_CELL = 0, 1
NO_GLYPH = 0xFFFF


def _zstd_params(raw_len, level):
    wl = min(27, max(10, math.ceil(math.log2(max(raw_len, 2)))))
    return zstd.ZstdCompressionParameters.from_level(level, window_log=wl)


def _compress(buf, level):
    return zstd.ZstdCompressor(compression_params=_zstd_params(len(buf), level)).compress(buf)


def _decompress(buf, raw_len):
    return zstd.ZstdDecompressor().decompress(buf, max_output_size=raw_len)


def _wrapping_delta(a):
    """a: (n, cells) unsigned. Row 0 is kept as is; the others become a[i] - a[i-1] (mod 2^bits)."""
    d = a.copy()
    d[1:] = a[1:] - a[:-1]
    return d


class NativeWriter:
    """Streams frames in; one GOP at a time is held in memory."""

    def __init__(self, path, cols, rows, fps, chars, *, gop=120, level=19, meta=None,
                 atlas=None, carry_hidden_fg=True, loops=True):
        self.path, self.cols, self.rows, self.fps = path, cols, rows, int(fps)
        self.n_cells = cols * rows
        self.chars = chars
        self.gb = 1 if len(chars) <= 256 else 2
        self.gdtype = np.uint8 if self.gb == 1 else np.uint16
        self.gop, self.level = int(gop), int(level)
        self.carry = carry_hidden_fg
        self.blank = chars.index(" ") if " " in chars else NO_GLYPH
        self.flags = (FLAG_HIDDEN_FG_CARRIED if carry_hidden_fg else 0) | (FLAG_LOOPS if loops else 0)
        self.meta = dict(meta or {})
        self.atlas = atlas                       # (out_w, out_h, cw, ch, coverage u8 (glyphs, ch, cw))
        self.n_frames = 0
        self.gops = []
        self.sha = hashlib.sha256()
        self._g = np.zeros((self.gop, self.n_cells), self.gdtype)
        self._f = np.zeros((self.gop, self.n_cells, 3), np.uint8)
        self._b = np.zeros((self.gop, self.n_cells, 3), np.uint8)
        self._fill = 0
        self._last_fg = np.zeros((self.n_cells, 3), np.uint8)
        self._pool = ThreadPoolExecutor(2)
        self.f = open(path, "wb")
        self.f.write(b"\0" * HEADER.size)

    # -- input ---------------------------------------------------------------
    def add(self, glyph, fg, bg):
        """glyph (rows, cols) ints, fg/bg (rows, cols, 3) uint8. Returns the fg actually stored."""
        g = np.asarray(glyph).reshape(-1)
        f = np.asarray(fg, np.uint8).reshape(-1, 3)
        b = np.asarray(bg, np.uint8).reshape(-1, 3)
        if self.carry and self.blank != NO_GLYPH:
            f = np.where((g == self.blank)[:, None], self._last_fg, f)
        self._last_fg = f
        i = self._fill
        self._g[i], self._f[i], self._b[i] = g, f, b
        self.sha.update(np.ascontiguousarray(g.astype("<u%d" % self.gb)).tobytes())
        self.sha.update(f.tobytes())
        self.sha.update(b.tobytes())
        self._fill += 1
        self.n_frames += 1
        if self._fill == self.gop:
            self._flush()
        return f.reshape(self.rows, self.cols, 3)

    # -- one group of pictures --------------------------------------------------
    def _planes(self, n):
        """Byte planes in normative order, each (n, cells) uint8, as temporal deltas."""
        g = _wrapping_delta(self._g[:n])
        planes = [(g & 0xFF).astype(np.uint8)]
        if self.gb == 2:
            planes.append((g >> 8).astype(np.uint8))
        for src in (self._f, self._b):
            for c in range(3):
                planes.append(_wrapping_delta(src[:n, :, c]))
        return planes

    def _flush(self):
        n = self._fill
        if not n:
            return
        P = np.stack(self._planes(n))                                  # (planes, n, cells)
        plane_major = np.ascontiguousarray(P).reshape(-1)
        cell_major = np.ascontiguousarray(P.transpose(2, 0, 1)).reshape(-1)   # (cells, planes, n)
        fa = self._pool.submit(_compress, plane_major.tobytes(), self.level)
        fb = self._pool.submit(_compress, cell_major.tobytes(), self.level)
        a, b = fa.result(), fb.result()
        layout, blob = (LAYOUT_PLANE, a) if len(a) <= len(b) else (LAYOUT_CELL, b)
        self.gops.append((self.n_frames - n, n, self.f.tell(), len(blob), plane_major.size,
                          layout, CODEC_ZSTD, zlib.crc32(blob)))
        self.f.write(blob)
        self._fill = 0

    # -- finish ------------------------------------------------------------------
    def close(self):
        self._flush()
        self._pool.shutdown()
        meta = dict(self.meta)
        meta.update(frame_sha256=self.sha.hexdigest(), frames=self.n_frames)
        sections = [
            (b"META", CODEC_RAW, json.dumps(meta, sort_keys=True).encode("utf-8")),
            (b"GLYF", CODEC_RAW, np.array([ord(c) for c in self.chars], "<u4").tobytes()),
            (b"GIDX", CODEC_RAW, b"".join(GOP_ENTRY.pack(a, b, c, d, e, f, g, 0, h)
                                          for a, b, c, d, e, f, g, h in self.gops)),
        ]
        if self.atlas is not None:
            w, h, cw, ch, cov = self.atlas
            raw = ATLAS_HEAD.pack(w, h, cw, ch) + np.ascontiguousarray(cov, np.uint8).tobytes()
            sections.append((b"ATLS", CODEC_ZSTD, raw))
        table = []
        for tag, codec, raw in sections:
            blob = _compress(raw, 19) if codec == CODEC_ZSTD else raw
            table.append((tag, codec, self.f.tell(), len(blob), len(raw)))
            self.f.write(blob)
        table_at = self.f.tell()
        for t in table:
            self.f.write(SECTION.pack(*t))
        head = HEADER.pack(MAGIC, VERSION[0], VERSION[1], self.flags, self.cols, self.rows,
                           self.fps, 1, self.n_frames, self.gop, self.gb, 0, len(self.chars),
                           self.blank, table_at, len(table), 0, 0)
        head = head[:52] + struct.pack("<I", zlib.crc32(head[:52])) + head[56:]
        self.f.seek(0)
        self.f.write(head)
        self.f.close()
        return self.path

    def __enter__(self):
        return self

    def __exit__(self, et, ev, tb):
        if et is None:
            self.close()
        else:
            self.f.close()


class NativeReader:
    """Reference decoder. A Rust renderer follows the same steps."""

    def __init__(self, path):
        self.path = path
        with open(path, "rb") as fh:
            self.data = fh.read()
        h = HEADER.unpack_from(self.data, 0)
        (magic, self.vmaj, self.vmin, self.flags, self.cols, self.rows, self.fps_num, self.fps_den,
         self.n_frames, self.gop, self.gb, _, self.n_glyphs, self.blank, table_at, n_sections,
         crc, _) = h
        if magic != MAGIC:
            raise ValueError("not an .asca file")
        if self.vmaj != VERSION[0]:
            raise ValueError(f"unsupported major version {self.vmaj}")
        if zlib.crc32(self.data[:52]) != crc:
            raise ValueError("header checksum mismatch")
        self.n_cells = self.cols * self.rows
        self.sections = {}
        for k in range(n_sections):
            tag, codec, off, stored, raw = SECTION.unpack_from(self.data, table_at + k * SECTION.size)
            body = self.data[off:off + stored]
            self.sections.setdefault(tag, []).append(_decompress(body, raw) if codec == CODEC_ZSTD else body)
        self.meta = json.loads(self.sections[b"META"][0])
        self.chars = "".join(chr(c) for c in np.frombuffer(self.sections[b"GLYF"][0], "<u4"))
        gidx = self.sections[b"GIDX"][0]
        self.gops = [GOP_ENTRY.unpack_from(gidx, k * GOP_ENTRY.size) for k in range(len(gidx) // GOP_ENTRY.size)]
        self.atlases = []
        for blob in self.sections.get(b"ATLS", []):
            w, hh, cw, ch = ATLAS_HEAD.unpack_from(blob, 0)
            cov = np.frombuffer(blob, np.uint8, offset=ATLAS_HEAD.size).reshape(self.n_glyphs, ch, cw)
            self.atlases.append((w, hh, cw, ch, cov))

    def decode_gop(self, k, check=True):
        first, n, off, stored, raw, layout, codec, _, crc = self.gops[k]
        body = self.data[off:off + stored]
        if check and zlib.crc32(body) != crc:
            raise ValueError(f"GOP {k} checksum mismatch")
        buf = np.frombuffer(_decompress(body, raw) if codec == CODEC_ZSTD else body, np.uint8)
        P = 7 if self.gb == 1 else 8
        if layout == LAYOUT_PLANE:
            planes = buf.reshape(P, n, self.n_cells)
        else:
            planes = buf.reshape(self.n_cells, P, n).transpose(1, 2, 0)
        if self.gb == 1:
            g = np.cumsum(planes[0], axis=0, dtype=np.uint8)
        else:
            d = planes[0].astype(np.uint16) | (planes[1].astype(np.uint16) << 8)
            g = np.cumsum(d, axis=0, dtype=np.uint16)
        c = np.cumsum(planes[P - 6:], axis=1, dtype=np.uint8)           # (6, n, cells)
        fg = c[:3].transpose(1, 2, 0)
        bg = c[3:].transpose(1, 2, 0)
        return g, fg, bg

    def frames(self, check=True):
        for k in range(len(self.gops)):
            g, fg, bg = self.decode_gop(k, check)
            for i in range(len(g)):
                yield (g[i].reshape(self.rows, self.cols).astype(np.int32),
                       fg[i].reshape(self.rows, self.cols, 3), bg[i].reshape(self.rows, self.cols, 3))

    def verify(self):
        """Decode everything, check every checksum and the whole-animation content hash."""
        sha, n = hashlib.sha256(), 0
        for g, fg, bg in self.frames(check=True):
            sha.update(np.ascontiguousarray(g.reshape(-1).astype("<u%d" % self.gb)).tobytes())
            sha.update(fg.reshape(-1, 3).tobytes())
            sha.update(bg.reshape(-1, 3).tobytes())
            n += 1
        ok = n == self.n_frames and sha.hexdigest() == self.meta["frame_sha256"]
        return ok, n


def cell_edges(total, parts):
    """Pixel boundaries of the cell grid: round(i * total / parts), halves to even."""
    i = np.arange(parts + 1, dtype=np.int64)
    q, r = np.divmod(i * total, parts)
    return q + ((2 * r > parts) | ((2 * r == parts) & (q % 2 == 1)))


class AtlasRaster:
    """The normative cells-to-pixels rule, driven only by data stored in the file."""

    def __init__(self, atlas, cols, rows):
        out_w, out_h, cw, ch, cov = atlas
        xs, ys = cell_edges(out_w, cols), cell_edges(out_h, rows)
        cx = np.repeat(np.arange(cols), np.diff(xs))
        cy = np.repeat(np.arange(rows), np.diff(ys))
        u, v = np.arange(out_w) - xs[cx], np.arange(out_h) - ys[cy]
        self.cell = (cy[:, None] * cols + cx[None, :]).astype(np.int32)
        self.local = (v[:, None] * cw + u[None, :]).astype(np.int32)
        self.atlas, self.cw, self.ch = cov.reshape(-1), cw, ch

    def __call__(self, glyph, fg, bg):
        g = glyph.reshape(-1)[self.cell].astype(np.int64)
        cov = self.atlas[g * (self.ch * self.cw) + self.local][..., None].astype(np.uint16)
        f = fg.reshape(-1, 3)[self.cell].astype(np.uint16)
        b = bg.reshape(-1, 3)[self.cell].astype(np.uint16)
        return ((f * cov + b * (255 - cov) + 127) // 255).astype(np.uint8)
