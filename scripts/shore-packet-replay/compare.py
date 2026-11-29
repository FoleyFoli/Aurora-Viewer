"""Assemble the matched v43/v44 ordinary and calm shoreline replays."""
import argparse
import hashlib
import json
from pathlib import Path
import runpy
import subprocess

import numpy as np
from PIL import Image, ImageDraw

prior = runpy.run_path(str(Path(__file__).resolve().parents[1] / "shore-front-replay" / "compare.py"))
COUNT, FPS = prior["COUNT"], prior["FPS"]
WIDTH, HEIGHT = 1040, 706
MODES = (("ordinary", 1.0, 0.65), ("calm", 0.45, 0.60))
VERSIONS = ("v43", "v44")


def frame(mode, i, directories, grids):
    caption, macro, micro = MODES[mode]
    page = Image.new("RGB", (WIDTH, HEIGHT), prior["PAPER"])
    draw = ImageDraw.Draw(page)
    label = prior["label"]
    label(draw, 22, 15, "Water meeting a sloping bank", 29, True)
    label(draw, 22, 54, f"{caption.capitalize()} water    ·    macro {macro:.2f}, micro {micro:.2f}    ·    foam off", 17, color=prior["MUTED"])
    draw.text((WIDTH - 22, 54), f"Wave clock   {i/FPS:.2f} s", font=prior["font"](17), fill=prior["MUTED"], anchor="rt")
    for version, left in zip(VERSIONS, (22, 530)):
        entry = (version, caption)
        label(draw, left, 88, version, 21, True)
        camera = prior["camera_image"](directories[entry], i)
        page.paste(camera.resize((488, 279), Image.Resampling.LANCZOS), (left, 120))
        page.paste(prior["footprint"](grids[entry], i, 488, 216), (left, 437))
    label(draw, 22, 411, "Water coverage from above", 16, True)
    label(draw, 22, 668, "Blue marks water over the known 1:16 bank. The dashed line is the still-water shoreline.", 16, color=prior["MUTED"])
    return page


def calm_edge(directory):
    """Physical edge selected by GPU ownership at native 384 x 240 resolution."""
    frames = [
        np.fromfile(directory / f"edge-{i:03}.rgb32f", dtype="<f4").reshape(-1, 3)
        for i in range(COUNT)
    ]
    deltas = np.concatenate(frames).astype(float)
    if not len(deltas) or not np.all(np.isfinite(deltas)):
        raise ValueError(f"Missing or non-finite calm shoreline samples in {directory}")
    luma = deltas @ np.array([0.2126, 0.7152, 0.0722])
    rgb = np.sqrt(np.mean(deltas ** 2, axis=1))
    counts = [len(a) for a in frames]
    return {
        "water_pixel_frames": len(deltas),
        "frames_with_samples": int(np.count_nonzero(counts)),
        "per_frame_sample_count_range": [min(counts), max(counts)],
        "absolute_linear_luminance_difference": {
            "median": float(np.median(abs(luma))), "p95": float(np.quantile(abs(luma), 0.95)),
        },
        "signed_linear_luminance_difference": {
            "median": float(np.median(luma)), "p05": float(np.quantile(luma, 0.05)),
            "p95": float(np.quantile(luma, 0.95)), "range": [float(luma.min()), float(luma.max())],
        },
        "linear_rgb_rms_difference": {
            "median": float(np.median(rgb)), "p95": float(np.quantile(rgb, 0.95)),
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("captures", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    directories = {(v, mode): args.captures / f"{v}-{mode}" for v in VERSIONS for mode, _, _ in MODES}
    grids = {k: prior["heights"](d) for k, d in directories.items()}
    base = args.output / "Shore-Packets-v44"
    records = {}
    for mode, macro, micro in MODES:
        entries = []
        for v in VERSIONS:
            d = directories[v, mode]
            bounds = prior["boundary"](grids[v, mode])
            row_front = bounds.cuts[:, (np.abs(bounds.rows) > 2.) & (np.abs(bounds.rows) < 4.8)]
            span = np.nanpercentile(row_front, 95, axis=1) - np.nanpercentile(row_front, 5, axis=1)
            info = {
                "version": v, "macro": macro, "micro": micro,
                "average_p95_minus_p05_inland_reach_m": float(np.nanmean(span)),
                "shoreline_reach_rms_across_time_and_rows_m": float(np.sqrt(np.nanmean(row_front ** 2))),
                "atlas_sha256": hashlib.sha256((d / "chart.rgba32f").read_bytes()).hexdigest(),
                "shader_sha256": {Path(line.split(maxsplit=1)[1].strip()).name: line.split()[0] for line in (d / "input.txt").read_text().splitlines()},
            }
            if mode == "calm":
                info["same_pixel_calm_bank_edge"] = calm_edge(d)
            entries.append(info)
        records[mode] = entries
    report = {
        "scope": "Controlled native GPU renderer. Same camera, six-sided rock and 1:16 bank for all four runs. The rock uses the terrain receiver entry and a fixed reflection material. This scene is separate from the full viewer cliff capture. No persistent foam input.",
        "sampling": "120 frames at 12 Hz for each mode, equal clocks. GPU-rasterized height grid with millimetre quantization. Reach measured across unobstructed rows 2–4.8 m either side of the rock centre.",
        "color": "The native replay encodes the per-channel linear GPU output as round(255*clamp(v,0,1)^(1/2.2)) once. The comparison crops and resizes these display-encoded pixels. The MP4 uses video-range BT.709 YUV with its gamma-2.2 transfer tagged as BT.470M.",
        "calm_edge_method": "At native 384 × 240, use water-owned fragments with a four-neighbour dry pixel whose opaque colour differs from the clear sky. Restrict to |x| < 3 m and 2 ≤ |y| < 4.8 m, away from rock, and remove image perimeter. Compare the raw linear RGB water against the underlying opaque colour at that exact pixel and wave clock. Linear luma uses Rec. 709 coefficients. Each version follows its own physical waterline, so the samples need not be the same physical points. Pool all 120 frames. One sloped sand receiver with simulated lighting, sea, camera and sample density.",
        "cases": records,
    }
    base.with_suffix(".json").write_text(json.dumps(report, indent=2) + "\n")
    frame(1, 68, directories, grids).save(base.with_suffix(".png"), optimize=True)
    cmd = [
        "ffmpeg", "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24",
        "-s", f"{WIDTH}x{HEIGHT}", "-r", str(FPS), "-i", "-", "-an",
        "-vf", "scale=in_range=pc:out_range=tv:out_color_matrix=bt709,format=yuv420p",
        "-c:v", "libx264", "-threads", "2", "-preset", "veryfast", "-crf", "18",
        "-x264-params", "colorprim=bt709:transfer=bt470m:colormatrix=bt709",
        "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt470m",
        "-color_range", "tv", "-movflags", "+faststart", str(base.with_suffix(".mp4")),
    ]
    with subprocess.Popen(cmd, stdin=subprocess.PIPE) as proc:
        for k in range(2):
            for i in range(COUNT):
                proc.stdin.write(frame(k, i, directories, grids).tobytes())
        proc.stdin.close()
        if proc.wait():
            raise SystemExit("FFmpeg failed")


if __name__ == "__main__":
    main()
