"""Encode the matched frames and the independent hull-height diagnostic."""

from functools import lru_cache
import json
import os
from pathlib import Path
import subprocess

import numpy as np
from PIL import Image, ImageDraw, ImageFont

from fields import (
    controls,
    digest,
    height_at,
    read_field,
    shape_replay,
    straight_profiles,
    NEW,
    OLD,
    REFERENCE,
)
from gpu import A, Q

ROOT = Path(os.environ["WATER_REPLAY_OUT"])
NAME = "Aurora-Water-v33-Wake-Shape"
W, H, FPS = 704, 396, 15
FRAME = (2 * W + 32, H + 100)
BG, TEXT, MUTED = (22, 30, 38), (241, 245, 246), (181, 196, 205)
# title, mph, low sun, grazing camera, hull only, wider chase, start, exclusive end
CASES = [
    ("Hull waves in daylight", 21, False, False, True, False, 44, 92),
    ("Hull height from above", 21, False, False, True, True, 53, 114),
    ("Hull waves at grazing sunset", 21, True, True, True, False, 46, 90),
    ("Foam and hull waves in daylight", 21, False, False, False, False, 52, 124),
    ("Foam and hull waves at sunset", 21, True, True, False, False, 48, 90),
    ("Slower boat in daylight", 7, False, False, False, False, 110, 177),
]
STILLS = {0: 69, 1: 69, 4: 69}
SHEET_TITLES = {
    0: "Daylight  /  21 mph  /  hull waves with foam switched off",
    1: "Hull height  /  warm crests, blue troughs  /  fixed scale from −15 to +15 cm",
    4: "Grazing sunset  /  21 mph  /  hull waves with foam",
}


@lru_cache
def font(px, bold=False):
    if os.name == "nt":
        name = (
            r"C:\Windows\Fonts\arialbd.ttf" if bold else r"C:\Windows\Fonts\arial.ttf"
        )
    else:
        name = (
            "/usr/share/fonts/truetype/liberation/LiberationSans-"
            + ("Bold" if bold else "Regular")
            + ".ttf"
        )
    return ImageFont.truetype(
        os.environ.get("WATER_FONT_BOLD" if bold else "WATER_FONT", name), px
    )


def label(draw, x, y, text, px=17, color=TEXT, bold=False, anchor="lt"):
    draw.text((x, y), text, font=font(px, bold), fill=color, anchor=anchor)


def height_panel(r, mph, frame, index):
    # Same 41.8 x 23.5 m heading-up chart in both columns. Only hull displacement.
    _, x, y, heading, *_ = r.poses[mph][frame]
    forward = np.array([np.cos(heading), np.sin(heading)])
    right = np.array([forward[1], -forward[0]])
    pitch = 23.5 / H
    gx, gy = np.meshgrid(
        (np.arange(W) + 0.5 - W / 2) * pitch, 4.5 - (np.arange(H) + 0.5) * pitch
    )
    chart = read_field(r, index)[:, :, 2]
    z = height_at(
        r,
        chart,
        x + right[0] * gx + forward[0] * gy,
        y + right[1] * gx + forward[1] * gy,
    )
    warm, cold, zero = (
        np.array([253, 176, 88]),
        np.array([73, 179, 226]),
        np.array([32, 43, 55]),
    )
    amount = np.minimum(np.abs(z) / 0.15, 1.0)[..., None]
    pix = zero + amount * (np.where((z > 0)[..., None], warm, cold) - zero)
    im = Image.fromarray(pix.astype("uint8"))
    d = ImageDraw.Draw(im)
    # Mark the hull waterline dimensions of the 6 m x 2.2 m course source.
    cx, cy = W / 2, 4.5 / pitch
    b, length = 1.1 / pitch, 3.0 / pitch
    hull = [
        (cx, cy - length),
        (cx + b, cy - length * 0.26),
        (cx + b, cy + length),
        (cx - b, cy + length),
        (cx - b, cy - length * 0.26),
    ]
    d.polygon(hull, fill=(52, 62, 70), outline=(207, 219, 224), width=2)
    bar = round(5 / pitch)
    d.line([(18, H - 22), (18 + bar, H - 22)], fill=TEXT, width=2)
    d.line([(18, H - 25), (18, H - 19)], fill=TEXT, width=2)
    d.line([(18 + bar, H - 25), (18 + bar, H - 19)], fill=TEXT, width=2)
    label(d, 18, H - 45, "5 m", 15, color=MUTED)
    return im


def compose(pair, title, subtitle, stage):
    im = Image.new("RGB", FRAME, BG)
    d = ImageDraw.Draw(im)
    label(d, 12, 10, title, 24, bold=True)
    label(d, FRAME[0] - 12, 15, stage, 18, anchor="rt")
    for i, panel in enumerate(pair):
        left = 12 + (W + 8) * i
        label(d, left, 46, f"v{32 + i}", 20, bold=True)
        im.paste(panel, (left, 70))
    label(d, 12, 70 + H + 8, subtitle, 15, color=MUTED)
    return im


def encode():
    ROOT.mkdir(parents=True, exist_ok=True)
    r = shape_replay(W, H)
    results = {
        "adapter": dict(A.info),
        "wake_shaders": {
            "v32": digest(OLD / "water_wake.wgsl"),
            "v33": digest(NEW / "water_wake.wgsl"),
        },
        "shared_shaders": REFERENCE,
        "input_files": {file.name: digest(file) for file in sorted(Q.glob("*.bin"))},
        "width": FRAME[0],
        "height": FRAME[1],
        "fps": FPS,
    }
    results["controls"] = controls(r)
    results["straight_profiles"] = straight_profiles(r)
    print("Controls and straight-course survey complete", flush=True)
    tmp = Q / "wake-shape-video.mp4"
    args = [
        "ffmpeg",
        "-v",
        "error",
        "-y",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-s",
        f"{FRAME[0]}x{FRAME[1]}",
        "-r",
        str(FPS),
        "-i",
        "-",
        "-c:v",
        "libx264",
        "-preset",
        "veryfast",
        "-threads",
        "2",
        "-crf",
        "16",
        "-pix_fmt",
        "yuv420p",
        str(tmp),
    ]
    chapters, stills = [], {}
    count = 0
    with subprocess.Popen(args, stdin=subprocess.PIPE) as proc:
        for j, (title, mph, low, grazing, hull, trail, start, end) in enumerate(CASES):
            first = count
            for frame in range(start, end):
                r.set_frame(
                    mph, frame, low=low, grazing=grazing, hull_only=hull, trail=trail
                )
                if j == 1:
                    pair = [height_panel(r, mph, frame, i) for i in range(2)]
                    subtitle = "Wake displacement only   /   warm crests, blue troughs   /   fixed −15 to +15 cm scale"
                else:
                    pair = [Image.fromarray(r.draw(i)) for i in range(2)]
                    subtitle = "Matched simulated course, FFT water and lighting   /   controlled offscreen replay"
                if STILLS.get(j) == frame:
                    stills[j] = pair
                t, _, _, heading, speed, _ = r.poses[mph][frame]
                phase = "Straight" if heading < 1.58 else "Port turn"
                if speed < 0.05:
                    phase = "Stopped"
                stage = f"{mph} mph course   /   {phase}   /   {max(0, t - 2):.1f} s"
                proc.stdin.write(compose(pair, title, subtitle, stage).tobytes())
                count += 1
            chapters.append(
                {
                    "name": title,
                    "mph": mph,
                    "start": first / FPS,
                    "end": count / FPS,
                    "course_first_frame": start,
                    "course_end_exclusive": end,
                }
            )
            print(f"{title} ({count} frames)", flush=True)
        proc.stdin.close()
        if proc.wait():
            raise RuntimeError("Failed to encode wake movie")
    meta = Q / "shape-chapters.ffmeta"
    meta.write_text(
        ";FFMETADATA1\n"
        + "".join(
            f"[CHAPTER]\nTIMEBASE=1/1000\nSTART={round(c['start'] * 1000)}\nEND={round(c['end'] * 1000)}\ntitle={c['name']}\n"
            for c in chapters
        )
    )
    subprocess.run(
        [
            "ffmpeg",
            "-v",
            "error",
            "-y",
            "-i",
            str(tmp),
            "-f",
            "ffmetadata",
            "-i",
            str(meta),
            "-map_metadata",
            "1",
            "-map",
            "0:v",
            "-c",
            "copy",
            "-movflags",
            "+faststart",
            str(ROOT / (NAME + ".mp4")),
        ],
        check=True,
    )
    sheet = Image.new("RGB", (FRAME[0], 83 + 3 * (H + 48) + 28), BG)
    d = ImageDraw.Draw(sheet)
    label(d, 12, 13, "Aurora  /  Boat wake shape", 26, bold=True)
    for index in range(2):
        label(d, 12 + (W + 8) * index, 52, f"v{32 + index}", 22, bold=True)
    for row, j in enumerate(STILLS):
        y = 87 + row * (H + 48)
        label(d, 12, y, SHEET_TITLES[j], 17, color=MUTED)
        for index, panel in enumerate(stills[j]):
            sheet.paste(panel, (12 + (W + 8) * index, y + 27))
    label(
        d,
        12,
        sheet.height - 26,
        "Same straight-course instant in all six panels. Controlled software Vulkan replay.",
        16,
        color=MUTED,
    )
    sheet.save(ROOT / (NAME + ".png"), optimize=True)
    results.update({"chapters": chapters, "frame_pairs": count})
    (Q / "replay-results.json").write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    encode()
