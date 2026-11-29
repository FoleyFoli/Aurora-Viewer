"""Record synchronized v31/v32 views, then measure identical controls using the same GPU pipeline."""

from pathlib import Path
from PIL import Image, ImageFont, ImageDraw
import subprocess, os, json, time, sys, hashlib
import numpy as np
from gpu import Replay, Q, OLD, NEW

out = Path(os.environ.get("WATER_REPLAY_OUT", Q.parent)).resolve()
out.mkdir(parents=True, exist_ok=True)
base = "Aurora-Water-v32-Wake-Material"
w, h = 704, 396
fps = 15
cases = [
    ("Daylight", 7, False, False, 68, 171),
    ("Daylight", 21, False, False, 48, 126),
    ("Low sun", 7, True, False, 101, 169),
    ("Low sun", 21, True, False, 48, 117),
    ("Low sun at grazing incidence", 21, True, True, 46, 79),
]
still_cases = [(1, 63), (3, 66), (4, 62)]
r = Replay(w, h)
dark = (17, 24, 31)
fg = (240, 243, 244)
muted = (166, 182, 193)
regular = os.environ.get(
    "WATER_FONT",
    r"C:\Windows\Fonts\arial.ttf"
    if os.name == "nt"
    else "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
)
bold = os.environ.get(
    "WATER_FONT_BOLD",
    r"C:\Windows\Fonts\arialbd.ttf"
    if os.name == "nt"
    else "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
)


def font(px, b=False):
    return ImageFont.truetype(bold if b else regular, px)


def txt(draw, xy, word, size, fill=fg, b=False):
    draw.text(xy, word, font=font(size, b), fill=fill, anchor="lt")


W = 2 * w + 32
H = h + 110
movie = out / (base + ".mp4")
tmp = Q / "raw-output.mp4"
with subprocess.Popen(
    [
        "ffmpeg",
        "-loglevel",
        "error",
        "-y",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-s",
        f"{W}x{H}",
        "-r",
        str(fps),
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
        "-movflags",
        "+faststart",
        str(tmp),
    ],
    stdin=subprocess.PIPE,
) as proc:
    sheet = {}
    results = {"cases": [], "controls": []}
    chapters = []
    curr = 0
    for j, (title, mph, low, grazing, start, stop) in enumerate(cases):
        ch_start = int(curr * 1000 / fps)
        name = f"{title}  /  {mph} mph"
        diff = 0
        equal = 0
        for f in range(start, stop):
            r.set_frame(mph, f, low, grazing=grazing)
            a, b = [r.draw(i) for i in range(2)]
            eq = np.all(a == b, axis=2)
            equal += int(eq.sum())
            diff += int((~eq).sum())
            view = Image.new("RGB", (W, H), dark)
            dd = ImageDraw.Draw(view)
            txt(dd, (12, 12), "Aurora  /  Wake material", 22, b=True)
            txt(dd, (W - 12 - dd.textlength(name, font=font(21)), 14), name, 21)
            txt(dd, (12, 49), "v31", 19, b=True)
            txt(dd, (w + 20, 49), "v32", 19, b=True)
            for k, arr in enumerate([a, b]):
                view.paste(Image.fromarray(arr), (12 + k * (w + 8), 76))
            txt(
                dd,
                (12, h + 85),
                "Matched native course and FFT phase  ·  controlled material fixture",
                14,
                muted,
            )
            t, speed = r.poses[mph][f][[0, 4]]
            phase = (
                "Straight"
                if r.poses[mph][f][3] < 1.578
                else ("Stopped" if speed < 0.05 else "Port turn")
            )
            label = f"{phase}   /   course {max(t - 2, 0):.1f} s"
            txt(
                dd,
                (W - 12 - dd.textlength(label, font=font(14)), h + 85),
                label,
                14,
                muted,
            )
            proc.stdin.write(view.tobytes())
            curr += 1
            if (j, f) in still_cases:
                sheet[j] = (Image.fromarray(a), Image.fromarray(b), title)
        chapters.append((ch_start, int(curr * 1000 / fps), name))
        results["cases"].append(
            {
                "case": name,
                "frames": stop - start,
                "different_pixels": diff,
                "identical_pixels": equal,
            }
        )
        print("finished", name, time.ctime(), flush=True)
    proc.stdin.close()
    assert proc.wait() == 0
meta = ";FFMETADATA1\n" + "".join(
    f"[CHAPTER]\nTIMEBASE=1/1000\nSTART={s}\nEND={e}\ntitle={n}\n"
    for s, e, n in chapters
)
(Q / "chapters.ffmeta").write_text(meta)
subprocess.run(
    [
        "ffmpeg",
        "-loglevel",
        "error",
        "-y",
        "-i",
        str(tmp),
        "-f",
        "ffmetadata",
        "-i",
        str(Q / "chapters.ffmeta"),
        "-map_metadata",
        "1",
        "-map",
        "0:v",
        "-c",
        "copy",
        "-movflags",
        "+faststart",
        str(movie),
    ],
    check=True,
)
sheet_im = Image.new("RGB", (W, 91 + 3 * (h + 44) + 30), dark)
dd = ImageDraw.Draw(sheet_im)
txt(dd, (12, 12), "Aurora  /  Wake material", 27, b=True)
txt(dd, (12, 51), "v31", 22, b=True)
txt(dd, (w + 20, 51), "v32", 22, b=True)
for n, (j, _) in enumerate(still_cases):
    a, b, title = sheet[j]
    y = 88 + n * (44 + h)
    txt(dd, (12, y), title + "  /  21 mph", 17, muted)
    for k, im in enumerate([a, b]):
        sheet_im.paste(im, (12 + k * (w + 8), y + 28))
txt(
    dd,
    (12, sheet_im.height - 30),
    "Matched boat pose, lighting and FFT water phase in each pair. Software Vulkan near-field material fixture.",
    16,
    muted,
)
sheet_im.save(out / (base + ".png"), optimize=True)
for low in [False, True]:
    for label, index, disabled in [
        ("wake disabled", 59, True),
        ("at rest after dissipation", 260, False),
    ]:
        r.set_frame(21, index, low, without=disabled)
        a, b = [r.draw(i) for i in range(2)]
        err = np.abs(a.astype(int) - b)
        results["controls"].append(
            dict(
                label=label,
                low_sun=low,
                max_error_rgb8=int(err.max()),
                pixels_different=int(np.any(err, axis=2).sum()),
            )
        )
from controls import measure

results["controls"].extend(measure(r))
results["chapters"] = chapters
results["rgb_frames"] = curr
results["width"] = W
results["height"] = H
results["shader_files"] = {}
for tag, src in [("v31", OLD), ("v32", NEW)]:
    results["shader_files"][tag] = {
        n: hashlib.sha256(
            ((OLD if n == "water_wake.wgsl" else src) / n).read_bytes()
        ).hexdigest()
        for n in [
            "common.wgsl",
            "env.wgsl",
            "water_wake.wgsl",
            "ocean.wgsl",
            "ocean_spectral_build.wgsl",
            "ocean_distant.wgsl",
        ]
    }
(Q / "replay-results.json").write_text(json.dumps(results, indent=2))
print(results["controls"], flush=True)
