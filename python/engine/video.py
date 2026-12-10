"""Raw frames -> MP4 through whichever local ffmpeg can accept a pipe."""
import glob
import os
import shutil
import subprocess


def find_ffmpeg(explicit=None):
    local = os.environ.get("LOCALAPPDATA", "")
    candidates = [explicit, os.environ.get("FFMPEG"), shutil.which("ffmpeg")]
    candidates += sorted(glob.glob(os.path.join(local, "CapCut", "Apps", "*", "ffmpeg.exe")), reverse=True)
    for c in candidates:
        if c and os.path.isfile(c):
            return c
    raise RuntimeError("ffmpeg not found; pass --ffmpeg or set FFMPEG")


class Encoder:
    def __init__(self, ffmpeg, out, size, fps, codec="h264_nvenc", quality=8):
        w, h = size
        cmd = [ffmpeg, "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24",
               "-s", f"{w}x{h}", "-r", str(fps), "-i", "-", "-an", "-c:v", codec,
               "-pix_fmt", "yuv420p"]
        if codec.endswith("nvenc"):
            cmd += ["-preset", "p6", "-rc", "constqp", "-qp", str(quality),
                    "-i_qfactor", "1.0", "-i_qoffset", "0"]
        # one keyframe per loop: each extra one changes the coding noise and makes
        # the fine glyph texture visibly "pulse"
        cmd += ["-g", "100000", "-movflags", "+faststart", str(out)]
        self.proc = subprocess.Popen(cmd, stdin=subprocess.PIPE)

    def __enter__(self):
        return self

    def write(self, frame):
        self.proc.stdin.write(frame.tobytes())

    def __exit__(self, exc_type, exc, tb):
        self.proc.stdin.close()
        if self.proc.wait() and exc_type is None:
            raise RuntimeError("ffmpeg failed")
