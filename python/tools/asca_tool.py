"""Inspect, verify and preview .asca native animation files.

  python tools/asca_tool.py info    FILE.asca
  python tools/asca_tool.py verify  FILE.asca
  python tools/asca_tool.py png     FILE.asca FRAME out.png
  python tools/asca_tool.py compare FILE.asca MASTER.mp4 [--every 48]
"""
import argparse
import subprocess
import sys
from pathlib import Path

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from engine.native import NativeReader, AtlasRaster, LAYOUT_CELL   # noqa: E402
from engine.video import find_ffmpeg                                # noqa: E402


def info(r, path):
    size = Path(path).stat().st_size
    raw = r.n_frames * r.n_cells * (r.gb + 6)
    print(f"{path}\n  version {r.vmaj}.{r.vmin}  flags {r.flags:#x}  grid {r.cols}x{r.rows}  "
          f"{r.n_frames} frames @ {r.fps_num}/{r.fps_den} fps  ({r.n_frames * r.fps_den / r.fps_num:.2f} s)")
    print(f"  glyphs {r.n_glyphs}: {r.chars!r}")
    print(f"  GOPs {len(r.gops)} x {r.gop} frames, cell-major {sum(g[5] == LAYOUT_CELL for g in r.gops)}")
    print(f"  atlases {[(a[0], a[1], a[2], a[3]) for a in r.atlases]}")
    print(f"  file {size / 1e6:.3f} MB, {size / r.n_frames / 1024:.2f} KB/frame, "
          f"uncompressed cell data {raw / 1e6:.1f} MB ({raw / size:.0f}x)")
    print(f"  meta {r.meta}")


def video_frames(ffmpeg, video, w, h, every):
    cmd = [ffmpeg, "-loglevel", "error", "-i", str(video), "-vf", rf"select='not(mod(n,{every}))'",
           "-vsync", "0", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]
    p = subprocess.Popen(cmd, stdout=subprocess.PIPE)
    n = w * h * 3
    k = 0
    while True:
        buf = p.stdout.read(n)
        if len(buf) < n:
            break
        yield k * every, np.frombuffer(buf, np.uint8).reshape(h, w, 3)
        k += 1
    p.wait()


def compare(r, video, every, ffmpeg=None):
    if not r.atlases:
        raise SystemExit("file has no atlas to rasterise with")
    w, h = r.atlases[0][:2]
    ras = AtlasRaster(r.atlases[0], r.cols, r.rows)
    want = set(range(0, r.n_frames, every))
    native = {}
    for i, (g, fg, bg) in enumerate(r.frames()):
        if i in want:
            native[i] = ras(g, fg, bg)
    rows = []
    for i, vf in video_frames(find_ffmpeg(ffmpeg), video, w, h, every):
        d = native[i].astype(np.int16) - vf.astype(np.int16)
        mse = float((d * d).mean())
        rows.append((i, 10 * np.log10(255 ** 2 / mse) if mse else 99.0, float(np.abs(d).mean()), int(np.abs(d).max())))
    psnr = np.array([x[1] for x in rows])
    print(f"compared {len(rows)} frames against {video}")
    print(f"  PSNR native-raster vs video  min {psnr.min():.2f} dB  mean {psnr.mean():.2f} dB  "
          f"(mean abs error {np.mean([x[2] for x in rows]):.3f}/255)")
    return rows


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("cmd", choices=["info", "verify", "png", "compare"])
    ap.add_argument("file")
    ap.add_argument("arg", nargs="*")
    ap.add_argument("--every", type=int, default=48)
    ap.add_argument("--ffmpeg")
    a = ap.parse_args()
    r = NativeReader(a.file)
    if a.cmd == "info":
        info(r, a.file)
    elif a.cmd == "verify":
        ok, n = r.verify()
        print(("OK" if ok else "FAILED") + f": {n} frames, checksums and content hash")
        sys.exit(0 if ok else 1)
    elif a.cmd == "png":
        k = int(a.arg[0])
        for i, (g, fg, bg) in enumerate(r.frames()):
            if i == k:
                Image.fromarray(AtlasRaster(r.atlases[0], r.cols, r.rows)(g, fg, bg)).save(a.arg[1])
                break
    else:
        compare(r, a.arg[0], a.every, a.ffmpeg)


if __name__ == "__main__":
    main()
