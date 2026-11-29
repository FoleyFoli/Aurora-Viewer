"""Produce four matched video passes, an at-a-glance still, and linear diagnostic measurements."""

import hashlib
import json
import os
import subprocess
from pathlib import Path

import numpy as np
from contact_fixture import NEW, OLD, Course, Q
from gpu import A
from model import STATIONS
from PIL import Image, ImageDraw, ImageFont

OUT = Path(os.environ["WATER_REPLAY_OUT"])
NAME = "Aurora-Water-v34-Hull-Contact"
W, H = 576, 324
FPS = 15
R = Course(W, H)
DARK = (20, 31, 39)
MID = (44, 63, 72)
LIGHT = (242, 245, 245)
MUTED = (164, 192, 199)


def font(size, bold=False):
    names = (
        ("DejaVuSans-Bold.ttf", "arialbd.ttf")
        if bold
        else ("DejaVuSans.ttf", "arial.ttf")
    )
    for name in names:
        try:
            return ImageFont.truetype(name, size)
        except OSError:
            pass
    return ImageFont.load_default(size=size)


def text(d, x, y, words, size, bold=False, color=LIGHT):
    d.text((x, y), words, font=font(size, bold), fill=color, anchor="lt")


def image(ver, mode):
    return Image.fromarray(R.beauty(ver, mode))


def stats(mph, i, view, low):
    R.frame(mph, i, view, low)
    coords = R.optical(0, 4)
    v33 = R.optical(0, 5)
    v34 = R.optical(1, 5)
    film = R.optical(1, 4)
    x, y = coords[:, :, :2].transpose(2, 0, 1)
    beam = np.interp(x, STATIONS[:, 0], STATIONS[:, 1])
    visible = (v33[:, :, 0] >= 0) & (v34[:, :, 0] >= 0)
    shoulder = (
        visible
        & (x > -0.25)
        & (x < 2.70)
        & (abs(y) > 0.80 * beam)
        & (abs(y) < beam + 1.25)
    )
    old_lum = v33.sum(-1)
    bright = shoulder & (old_lum >= np.quantile(old_lum[shoulder], 0.85))
    events = R.hist[mph][i]
    live = events[events[:, 9] == 10]
    means = []
    for positions, lit in [(coords, v33), (film, v34)]:
        parts = lit[bright].mean(0, dtype=np.float64)
        means.append(
            dict(
                film_coverage=float(positions[:, :, 2][bright].mean()),
                luminance=float(parts.sum()),
                linear_contributions=parts.tolist(),
                luminance_shares=(parts / parts.sum()).tolist(),
            )
        )
    base, surface, sheet, full = [
        R.beauty(version, mode)
        for version, mode in [(0, "surface"), (1, "surface"), (1, "sheet"), (1, "full")]
    ]
    changed = lambda a, b: int(np.any(a != b, axis=-1).sum())
    # Unaffected scene control at least 5m laterally from boat on screen.
    exterior = visible & (np.abs(y) > 5) & (abs(x) < 3.0)
    diff = np.abs(base.astype(np.int16) - full.astype(np.int16))
    return dict(
        target_mph=mph,
        actual_mph=float(R.poses[mph][i, 4] / 0.44704),
        frame=i,
        sim_seconds=float(R.poses[mph][i, 0]),
        heel_degrees=float(np.rad2deg(R.heels[mph][i])),
        view=view,
        sun_degrees=5 if low else 51,
        visible_shoulder_pixels=int(shoulder.sum()),
        brightest_pixels=int(bright.sum()),
        v33=means[0],
        v34_surface=means[1],
        port_starboard_strength={str(int(e[6])): float(e[7]) for e in live},
        landing_records=int((events[:, 9] == 11).sum()),
        changed_pixels={
            "v33_to_v34_surface": changed(base, surface),
            "surface_to_sheet": changed(surface, sheet),
            "sheet_to_full": changed(sheet, full),
            "v33_to_full": changed(base, full),
        },
        exterior_control_pixels=int(exterior.sum()),
        exterior_max_channel_delta=int(diff[exterior].max())
        if exterior.any()
        else None,
    )


def still():
    # Matched near-hull crops, native pixel sampling. The lower strip retains
    # a complete side and stern-quarter hull for spatial context.
    w, h = 464, 235
    gap = 4
    poster = Image.new("RGB", (3 * w + 2 * gap, 80 + 36 + 3 * (h + 34) + 34), DARK)
    d = ImageDraw.Draw(poster)
    text(d, 18, 12, "Water at the hull", 33, True)
    text(
        d,
        18,
        53,
        "AURORA WATER  /  v33–v34  /  matched offscreen replay",
        15,
        color=MUTED,
    )
    for k, label in enumerate(
        (
            "v33   /   released",
            "v34   /   surface aeration",
            "v34   /   surface, sheet and spray",
        )
    ):
        text(d, k * (w + gap) + 12, 87, label, 17, True)
    for j, (m, i, v, low, label) in enumerate(
        [
            (
                21,
                85,
                "side",
                True,
                "21 mph  /  loaded port shoulder during the turn  /  low sun",
            ),
            (
                21,
                76,
                "chase",
                False,
                "21 mph  /  stern-quarter entering the turn  /  daylight",
            ),
            (7, 130, "side", False, "7 mph  /  upright on the straight  /  daylight"),
        ]
    ):
        y = 116 + j * (h + 34)
        text(d, 12, y + 3, label, 16, color=MUTED)
        R.frame(m, i, v, low)
        for k, (ver, mode) in enumerate(((0, "surface"), (1, "surface"), (1, "full"))):
            pic = image(ver, mode)
            # Preserve aspect ratio. For the broadside and chase views remove
            # only a narrow band of distant water and foreground.
            cropheight = round(W * h / w)
            pic = pic.crop(
                (
                    0,
                    round((H - cropheight) * 0.55),
                    W,
                    round((H - cropheight) * 0.55) + cropheight,
                )
            )
            poster.paste(
                pic.resize((w, h), Image.Resampling.LANCZOS), (k * (w + gap), y + 28)
            )
    text(
        d,
        12,
        poster.height - 23,
        "Same camera, six-metre test hull, ocean spectrum and course in each row. The left column runs the archived v33 wake shader.",
        13,
        color=MUTED,
    )
    poster.save(OUT / (NAME + ".png"))


def video():
    # Each chapter plays the native 15 fps samples at 1x real time. Pair
    # captures are rendered before the common pose or FFT advances.
    chapters = [
        (
            7,
            97,
            "side",
            False,
            (0, "surface", "v33  /  released"),
            (1, "full", "v34  /  complete"),
            "Straight run in daylight",
        ),
        (
            21,
            59,
            "side",
            True,
            (0, "surface", "v33  /  released"),
            (1, "full", "v34  /  complete"),
            "Heeled turn at low sun",
        ),
        (
            21,
            66,
            "chase",
            False,
            (1, "surface", "v34  /  surface only"),
            (1, "full", "v34  /  sheet and spray enabled"),
            "Stern-quarter view through the turn",
        ),
        (
            21,
            75,
            "side",
            False,
            (1, "sheet", "v34  /  spray off"),
            (1, "full", "v34  /  spray on"),
            "Airborne droplets through deceleration",
        ),
    ]
    vw, vh = W * 2 + 4, H + 98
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
        f"{vw}x{vh}",
        "-r",
        str(FPS),
        "-i",
        "-",
        "-an",
        "-c:v",
        "libx264",
        "-preset",
        "fast",
        "-crf",
        "16",
        "-pix_fmt",
        "yuv420p",
        "-movflags",
        "+faststart",
        str(OUT / (NAME + ".mp4")),
    ]
    with subprocess.Popen(cmd, stdin=subprocess.PIPE) as enc:
        for m, start, v, low, before, after, title in chapters:
            for i in range(start, start + 45):
                R.frame(m, i, v, low)
                canvas = Image.new("RGB", (vw, vh), DARK)
                d = ImageDraw.Draw(canvas)
                text(d, 14, 8, title, 23, True)
                text(
                    d, vw - 293, 13, "AURORA WATER   /   HULL CONTACT", 15, color=MUTED
                )
                for k, (ver, mode, label) in enumerate((before, after)):
                    x = k * (W + 4)
                    d.rectangle((x, 40, x + W, 68), fill=MID)
                    text(d, x + 12, 45, label, 16, True)
                    canvas.paste(image(ver, mode), (x, 69))
                actual = R.poses[m][i, 4] / 0.44704
                heel = abs(float(np.rad2deg(R.heels[m][i])))
                text(
                    d,
                    12,
                    76 + H,
                    f"{actual:.1f} mph     /     {heel:.1f}° heel     /     {5 if low else 51}° sun",
                    15,
                )
                text(
                    d,
                    vw - 314,
                    H + 76,
                    "Matched offscreen replay  ·  6 m hull",
                    15,
                    color=MUTED,
                )
                enc.stdin.write(canvas.tobytes())
            print("Rendered", title, flush=True)
        enc.stdin.close()
        if enc.wait():
            raise RuntimeError("ffmpeg failed")


if __name__ == "__main__":
    OUT.mkdir(parents=True, exist_ok=True)
    rows = [
        stats(*shot)
        for shot in [
            (21, 76, "side", True),
            (21, 85, "side", True),
            (21, 85, "chase", False),
            (21, 68, "chase", True),
            (7, 130, "side", False),
            (21, 140, "side", False),
        ]
    ]
    digest = lambda p: hashlib.sha256(p.read_bytes()).hexdigest()
    diagnostics = dict(
        adapter=dict(A.info),
        size=[W, H],
        fps=FPS,
        duration_seconds=12,
        native_emitters_compared="v33 and v34 native kind 9 records, pose, roll and FFT byte-equal at 842 course frames",
        conditions="Infinite deep water, 10 station 6 m hull, medium 256x256 regional wake, common native 128^2 FFT spectrum, controlled sky, sunlight unshadowed, ambient crest foam absent; linear luminance before sRGB and clipping.",
        selection="Visible water within -0.25 to +2.70 m longitudinally, absolute lateral distance between 80% of local half-beam and local half-beam plus 1.25 m. Select brightest 15% in archived v33 and retain those same pixels for v34.",
        channels=[
            "reflected environment",
            "sun disk",
            "water and submerged plume",
            "surface film",
        ],
        shader_sha256={
            path: digest(NEW / path)
            for path in ("env.wgsl", "water_wake.wgsl", "common.wgsl")
        },
        archived_wake_sha256=digest(OLD / "water_wake.wgsl"),
        spectrum_sha256=digest(Q / "spectrum.bin"),
        samples=rows,
    )
    (OUT / (NAME + ".json")).write_text(json.dumps(diagnostics, indent=2) + "\n")
    for row in rows:
        print(
            row["frame"],
            row["v33"]["luminance_shares"],
            row["v33"]["film_coverage"],
            row["v34_surface"]["film_coverage"],
            row["changed_pixels"],
            flush=True,
        )
    still()
    video()
