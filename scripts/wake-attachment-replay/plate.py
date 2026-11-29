"""Label the matched renders; all images shown here are ungraded GPU readbacks."""

import subprocess

from PIL import Image, ImageDraw, ImageFont

BG = "#13252f"
INK = "#ecf1f0"
MUTE = "#acc3c8"
GRID = "#3b5460"
OLD = "#ffb283"
NEW = "#6dded1"


def font(size, bold=False):
    for name in (
        ("DejaVuSans-Bold.ttf", "arialbd.ttf")
        if bold
        else ("DejaVuSans.ttf", "arial.ttf")
    ):
        try:
            return ImageFont.truetype(name, size)
        except OSError:
            pass
    return ImageFont.load_default(size=size)


def text(d, xy, label, size=18, color=INK, bold=False, anchor="lt"):
    d.text(xy, label, fill=color, font=font(size, bold), anchor=anchor)


def image(work, v, idx, reverse, mph=21):
    prefix = "reverse-" if reverse else ""
    return Image.open(work / v / "images" / f"{prefix}{mph}-{idx:03d}.png").convert(
        "RGB"
    )


def poster(work, out, stats, example):
    page = Image.new("RGB", (1316, 890), BG)
    draw = ImageDraw.Draw(page)
    text(draw, (20, 18), "Hull contact during a turn", 36, bold=True)
    text(
        draw,
        (22, 68),
        "Six-metre replay boat   /   21 mph   /   15.5° heel   /   5° sun",
        19,
        MUTE,
    )
    for j, (v, label) in enumerate(
        (
            ("v34", "v34   ·   Bounding-box estimate"),
            ("v35", "v35   ·   Mesh waterline"),
        )
    ):
        left = 12 + j * 652
        text(draw, (left + 8, 112), label, 22, bold=True)
        page.paste(image(work, v, 85, True).crop((0, 34, 640, 300)), (left, 145))
    text(
        draw,
        (20, 434),
        "Gap between the sheet root and the visible hull",
        26,
        bold=True,
    )
    text(
        draw,
        (21, 474),
        "Raised side of the pictured boat. Positive values are outside the hull.",
        17,
        MUTE,
    )
    x0, x1, y0, y1 = 82, 744, 522, 756
    pos_y = lambda cm: round(y1 - (cm + 15) * (y1 - y0) / 85)
    pos_x = lambda n: round(x0 + (x1 - x0) * n / 40)
    for tick in (-10, 0, 20, 40, 60):
        y = pos_y(tick)
        draw.line((x0, y, x1, y), GRID if tick else MUTE, width=2 if tick == 0 else 1)
        text(draw, (x0 - 10, y), f"{tick}", 15, MUTE, anchor="rm")
    text(draw, (24, y0 - 7), "cm", 15, MUTE)
    for j, title in enumerate(("Aft end", "Centre", "Forward end")):
        x = pos_x(j * 20)
        text(draw, (x, y1 + 8), title, 16, MUTE, anchor="mt")
    for col, key in [(OLD, 0), (NEW, 1)]:
        vals = example[key]["-1"]
        chain = []
        for idx, val in enumerate(vals):
            if val is None:
                if len(chain) > 1:
                    draw.line(chain, fill=col, width=4)
                chain = []
            else:
                chain.append((pos_x(idx), pos_y(100 * val)))
        if len(chain) > 1:
            draw.line(chain, fill=col, width=4)
        if vals[20] is not None:
            x, y = pos_x(20), pos_y(100 * vals[20])
            draw.ellipse((x - 5, y - 5, x + 5, y + 5), fill=col)
    for i, (col, v) in enumerate([(OLD, "v34"), (NEW, "v35")]):
        x = x0 + 105 * i
        draw.line((x, y1 + 56, x + 30, y1 + 56), col, width=4)
        text(draw, (x + 38, y1 + 56), v, 16, col, anchor="lm")
    draw.line((805, 514, 805, 813), GRID, width=1)
    text(draw, (838, 523), "Across 47 course frames", 23, bold=True)
    text(draw, (838, 560), "Both sides, matched wet stations", 16, MUTE)
    for j, (metric, label) in enumerate(
        [("rms_cm", "RMS gap"), ("p95_abs_cm", "95th percentile gap")]
    ):
        y = 613 + j * 82
        text(draw, (838, y), label, 17, MUTE)
        text(draw, (838, y + 25), f"{stats['v34'][metric]:.1f} cm", 26, OLD, bold=True)
        text(draw, (974, y + 27), "→", 23, MUTE)
        text(draw, (1017, y + 25), f"{stats['v35'][metric]:.1f} cm", 26, NEW, bold=True)
    draw.line((20, 831, 1296, 831), GRID, width=1)
    omitted = stats["counts"]["dry_half"]
    text(
        draw,
        (22, 848),
        f"Matched offscreen Vulkan replay  ·  {stats['paired']:,} paired positions measured  ·  {omitted} positions on verified dry half-sheets omitted",
        16,
        MUTE,
    )
    page.save(out / "Waterline-v35.png")


def video(work, out, samples):
    width, height = 1284, 452
    cmd = [
        "ffmpeg",
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-s",
        f"{width}x{height}",
        "-r",
        "15",
        "-i",
        "-",
        "-an",
        "-c:v",
        "libx264",
        "-crf",
        "16",
        "-preset",
        "fast",
        "-pix_fmt",
        "yuv420p",
        "-movflags",
        "+faststart",
        str(out / "Waterline-v35.mp4"),
    ]
    with subprocess.Popen(cmd, stdin=subprocess.PIPE) as proc:
        for reverse, label in [(False, "Loaded side"), (True, "Opposite side")]:
            for row in samples:
                i = row["frame"]
                if row["mph"] != 21 or not 62 <= i <= 108:
                    continue
                frame = Image.new("RGB", (width, height), BG)
                draw = ImageDraw.Draw(frame)
                for j, (v, ver) in enumerate(
                    (
                        ("v34", "v34   ·   Bounding-box estimate"),
                        ("v35", "v35   ·   Mesh waterline"),
                    )
                ):
                    left = j * 644
                    text(draw, (left + 12, 12), ver, 20, bold=True)
                    frame.paste(image(work, v, i, reverse), (left, 44))
                text(
                    draw,
                    (12, 420),
                    f"{label}   /   {abs(row['heel']):.1f}° heel    ·    Six-metre replay boat at low sun",
                    16,
                    MUTE,
                )
                text(
                    draw,
                    (width - 12, 420),
                    f"Course time  {i / 15:.2f} s",
                    16,
                    MUTE,
                    anchor="rt",
                )
                proc.stdin.write(frame.tobytes())
        proc.stdin.close()
        if proc.wait():
            raise RuntimeError("FFmpeg could not encode the matched capture")
