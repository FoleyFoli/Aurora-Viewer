"""Make synchronized shoreline material captures from two Aurora source trees."""

import argparse
from functools import lru_cache
import subprocess
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFont
from gpu import Device, Material, comparison_inputs
from measure import shared_phase, CRESTS

PAPER = "#f3f2ec"
INK = "#172d31"
MUTED = "#526566"
TEAL = "#255c63"


@lru_cache()
def font(size, bold=False):
    for name in (
        ("DejaVuSans-Bold.ttf", "arialbd.ttf")
        if bold
        else ("DejaVuSans.ttf", "arial.ttf")
    ):
        try:
            return ImageFont.truetype(name, size)
        except OSError:
            continue
    return ImageFont.load_default(size=size)


def text(d, x, y, s, size, bold=False, fill=INK):
    d.text((x, y), s, font=font(size, bold), fill=fill, anchor="lt")


def plan(m, t, w, h, length=12.0):
    pixels = m.render(
        w,
        h,
        shared_phase(t),
        length=length,
        ylow=-length / 2,
        cross_extent=0.68,
        age=0.12,
        read="color",
    )
    return Image.fromarray(pixels[:, :, :3])


def perspective(m, t, w, h):
    pix = m.render(w, h, shared_phase(t), mode=1, aspect=w / h, read="color")
    return Image.fromarray(pix[:, :, :3])


def one_plate(models, out):
    w = 1120
    canvas = Image.new("RGB", (w, 966), PAPER)
    d = ImageDraw.Draw(canvas)
    text(d, 40, 26, "Shore foam across three arrivals", 38, True)
    text(
        d,
        41,
        85,
        "Same 12 m stretch of straight coast, viewed from above. Each pair shares a wave phase.",
        19,
    )
    text(
        d,
        41,
        113,
        "The strip holds age and width fixed so you can follow each foam outline.",
        17,
        fill=MUTED,
    )
    x = 113
    panel_w = w - 40 - x
    for i, t in enumerate(CRESTS[:3]):
        y = 158 + i * 157
        text(d, x, y, f"Arrival {i+1}   ·   {t:.2f} s", 17, True)
        for j, (label, m) in enumerate(models):
            row_y = y + 28 + j * 55
            canvas.paste(plan(m, t, panel_w, 49), (x, row_y))
            text(d, 42, row_y + 14, label, 19, True, TEAL if j else MUTED)
    y = 634
    d.line((40, y, w - 40, y), fill="#bdc6bf", width=1)
    text(d, 40, y + 15, "At water level", 23, True)
    text(
        d, 258, y + 19, "Same approach, camera and lighting at 3.50 s.", 17, fill=MUTED
    )
    for j, (label, m) in enumerate(models):
        x = 40 + j * 525
        text(d, x, y + 56, label, 16, True, TEAL if j else MUTED)
        # Center-crop a 16:10 frame to enlarge the wave on the lower page.
        full = perspective(m, 3.5, 520, 325)
        canvas.paste(full.crop((0, 55, 520, 245)), (x, y + 83))
    text(
        d,
        40,
        925,
        "Aurora material replay on a planar test bank. Neutral lighting, with ocean reflections omitted.",
        16,
        fill=MUTED,
    )
    canvas.save(out, optimize=True)


def movie(models, out):
    w, h = 960, 496
    fps = 20
    secs = 12.0
    canvas = Image.new("RGB", (w, h), PAPER)
    header = ImageDraw.Draw(canvas)
    text(header, 18, 13, "Shoreline material replay", 25, True)
    for j, (label, _) in enumerate(models):
        x = 18 + 472 * j
        text(header, x, 53, label, 17, True, TEAL if j else MUTED)
    text(
        header,
        18,
        367,
        "Same 8 m of shoreline with film age and width held fixed",
        16,
        True,
    )
    text(
        header,
        18,
        467,
        "Synchronized wave phase  ·  12.5% grade  ·  neutral lighting",
        14,
        fill=MUTED,
    )
    command = [
        "ffmpeg",
        "-hide_banner",
        "-v",
        "error",
        "-y",
        "-f",
        "rawvideo",
        "-pixel_format",
        "rgb24",
        "-video_size",
        f"{w}x{h}",
        "-framerate",
        str(fps),
        "-i",
        "-",
        "-c:v",
        "libx264",
        "-threads",
        "2",
        "-crf",
        "17",
        "-pix_fmt",
        "yuv420p",
        "-movflags",
        "+faststart",
        str(out),
    ]
    proc = subprocess.Popen(command, stdin=subprocess.PIPE)
    try:
        for f in range(round(secs * fps)):
            t = 2.5 + f / fps
            im = canvas.copy()
            dr = ImageDraw.Draw(im)
            text(dr, 815, 21, f"{t:5.2f} s", 16, fill=MUTED)
            for j, (label, m) in enumerate(models):
                x = 18 + 472 * j
                im.paste(perspective(m, t, 454, 280), (x, 78))
                im.paste(plan(m, t, 454, 50, 8.0), (x, 399))
            proc.stdin.write(im.tobytes())
    finally:
        proc.stdin.close()
        if proc.wait():
            raise RuntimeError("ffmpeg failed")


def main():
    p = argparse.ArgumentParser(__doc__)
    p.add_argument("baseline", type=Path)
    p.add_argument("candidate", type=Path)
    p.add_argument("output", type=Path)
    a = p.parse_args()
    device = Device()
    models = [
        (label, Material(device, src))
        for label, src in comparison_inputs(a.baseline, a.candidate)
    ]
    if a.output.suffix == ".mp4":
        movie(models, a.output)
    else:
        one_plate(models, a.output)


if __name__ == "__main__":
    main()
