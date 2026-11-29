#!/usr/bin/env python3
"""Measure inward wave travel, crest lengths and temporal grouping on a 1:16 bank.

    python scripts/test-shore-packets.py --output packets.json
    python scripts/test-shore-packets.py --baseline /path/to/v43/shaders \
        --output packets.json --movie packets.mp4

Uses numpy and wgpu-py 0.31.1. Optional movie requires Pillow, ffmpeg and
DejaVu Sans. The measured field is the production weighted coastal elevation,
before optical shading, whole-mesh FFT, material coverage, and spray.
"""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess

import numpy as np
import wgpu

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("shore_travel", HERE / "test-shore-travel.py")
travel = importlib.util.module_from_spec(spec)
spec.loader.exec_module(travel)

NORMALS = ([1., 0.], [-1., 0.], [0., 1.], [.6, .8])
DISTANCES = [0., 2., 4., 7., 10., 16., 22., 32., 48.]
STRENGTHS = {"ordinary": 1., "calm": .45}

HEIGHT_PROBE = """
struct Probe { world:vec4f, control:vec4f, rebase:vec4f }
@group(0) @binding(0) var<storage,read> probes:array<Probe>;
@group(0) @binding(1) var terrain:texture_2d<f32>;
@group(0) @binding(2) var<storage,read_write> out:array<mat4x4f>;
@compute @workgroup_size(64) fn measure(@builtin(global_invocation_id) id:vec3u) {
    if(id.x>=arrayLength(&probes)){return;}
    let p=probes[id.x];
    let coast=shoreward_directed_sample(terrain,p.world.xy,20.,p.world.zw,p.control.z,p.control.xy);
    let h=coast.surface*coast.weight.x+vec3f(0.,coast.surface.x*coast.weight.yz);
    out[id.x][0]=vec4f(h,0.);
}
"""


def query(points, times, strength, heading):
    """Build a regular time series per world position using the shared clock."""
    rows = np.zeros((len(points), len(times), 12), dtype=np.float32)
    rows[:, :, :2] = points[:, None]
    rows[:, :, 2] = -1. - times
    rows[:, :, 3] = strength
    rows[:, :, 4:6] = heading
    rows[:, :, 6] = 1.
    return rows


def field(run, chart, rows):
    steps = rows.shape[:2]
    return run(chart, rows.reshape(-1, 12))[:, 0, :3].reshape(*steps, 3)


def motion(run, strength, require_inward):
    times = np.arange(240) * .20
    offsets = np.arange(-16., 17., 4.)
    results = {d: [] for d in DISTANCES}
    for normal in map(np.array, NORMALS):
        chart = travel.bank(normal)
        tangent = np.array([-normal[1], normal[0]])
        for heading in (travel.incident, -travel.incident):
            for distance in DISTANCES:
                points = 256. - distance*normal + offsets[:, None]*tangent
                values = field(run, chart, query(points, times, strength, heading))
                velocity = np.gradient(values[:, :, 0], times, axis=1)[:, 1:-1]
                gradient = values[:, 1:-1, 1:3]
                # For h=f(t-L.x), this regression recovers the arrival lag L.
                lag = -np.sum(gradient*velocity[:, :, None], axis=1) / np.sum(velocity**2, axis=1)[:, None]
                inward, along = lag @ normal, lag @ tangent
                angles = np.degrees(np.arctan2(abs(along), inward))
                results[distance].extend(zip(inward.tolist(), angles.tolist()))
    report = {}
    for distance, rows in results.items():
        lag, angle = np.array(rows).T
        if require_inward:
            assert lag.min() > 0., (strength, distance, lag.min())
            if 2. <= distance <= 7.:
                assert np.quantile(angle, .90) < 30., (strength, distance, angle)
        report[f"{distance:g}"] = {
            "minimum_inward_lag_s_per_m": float(lag.min()),
            "p50_inward_lag_s_per_m": float(np.median(lag)),
            "p50_abs_angle_from_inward_deg": float(np.median(angle)),
            "p90_abs_angle_from_inward_deg": float(np.quantile(angle, .90)),
        }
    return report


def segments(run, strength):
    times = np.arange(200) * .20
    along = np.arange(-32., 32.001, .5)
    points = np.stack([np.full(len(along), 251.), 256.+along], axis=1)
    h = field(run, travel.bank(np.array([1., 0.])), query(points, times, strength, travel.incident))[:, :, 0].T
    results = {}
    for name, threshold in [("fixed_4_cm", .04), ("relative_4_cm_times_amplitude", .04*strength)]:
        lengths, counts = [], []
        for row in h:
            crest = np.r_[0, (row >= threshold).astype(int), 0]
            edges = np.diff(crest)
            start, stop = np.flatnonzero(edges == 1), np.flatnonzero(edges == -1)
            lengths.extend(((stop-start)*.5).tolist())
            counts.append(len(start))
        histogram = np.bincount(counts)
        results[name] = {
            "threshold_m": threshold, "runs": len(lengths),
            "connected_length_p25_p50_p75_p90_m": np.quantile(lengths, [.25, .50, .75, .90]).tolist() if lengths else [],
            "crest_count_histogram_frames": {str(i): int(n) for i, n in enumerate(histogram) if n},
        }
    results["sampled_peak_m"] = float(h.max())
    results["sampled_trough_m"] = float(h.min())
    return results


def movie(path, runners):
    from PIL import Image, ImageDraw, ImageFont
    along = np.arange(-32., 32.01, .4)
    dist = np.arange(32., -4.01, -.4)
    a, d = np.meshgrid(along, dist)
    points = np.stack([256.-d, 256.+a], axis=-1).reshape(-1, 2)
    chart = travel.bank(np.array([1., 0.]))
    times = np.arange(96)/12.
    palette = np.array([[11, 40, 63], [22, 67, 89], [40, 101, 121],
                        [84, 164, 169], [161, 222, 204], [240, 246, 210]])
    levels = np.array([-.15, -.08, -.025, .025, .075, .15])
    font = ImageFont.truetype("DejaVuSans.ttf", 16)
    heading = ImageFont.truetype("DejaVuSans-Bold.ttf", 24)
    label = ImageFont.truetype("DejaVuSans-Bold.ttf", 16)
    columns = list(runners)
    frames = {}
    for version, run in runners.items():
        for title, strength in STRENGTHS.items():
            frames[version, title] = np.stack([
                field(run, chart, query(points, np.array([t]), strength, travel.incident))[:, 0, 0].reshape(d.shape)
                for t in times
            ])
    width, height = 1080, 750
    panel_size = (500, 268)
    process = subprocess.Popen(["ffmpeg", "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24",
                                "-s", f"{width}x{height}", "-r", "12", "-i", "-", "-c:v", "libx264",
                                "-crf", "20", "-pix_fmt", "yuv420p", "-movflags", "+faststart", str(path)],
                               stdin=subprocess.PIPE)
    for i, t in enumerate(times):
        canvas = Image.new("RGB", (width, height), "#0d1f27")
        draw = ImageDraw.Draw(canvas)
        draw.text((24, 13), "Where the incoming crests go", font=heading, fill="#eff5ed")
        draw.text((24, 47), "Native coastal elevation  /  64 m alongshore per panel  /  shoreward travel is downward", font=font, fill="#a9c5c9")
        draw.text((956, 20), f"{t:04.1f} s", font=heading, fill="#9bd7cc")
        for col, version in enumerate(columns):
            for row, title in enumerate(STRENGTHS):
                x, y = 24 + 526*col, 100 + 316*row
                draw.text((x, y-25), f"{version}  /  {title}", font=label, fill="#f4f4e8")
                h = frames[version, title][i]
                rgb = np.stack([np.interp(h, levels, palette[:, k]) for k in range(3)], axis=-1).astype(np.uint8)
                rgb[h < -d/16.] = [108, 96, 76]
                panel = Image.fromarray(rgb).resize(panel_size, Image.Resampling.BILINEAR)
                canvas.paste(panel, (x, y))
                draw.text((x, y+panel_size[1]+2), "32 m offshore at top    ·    4 m inland at bottom", font=font, fill="#abc2c5")
        draw.text((24, 706), "Darker blue = lower water    ·    Pale green = higher water    ·    Sand = bed above water    ·    Same scale in all views", font=font, fill="#d6e3dc")
        process.stdin.write(canvas.tobytes())
    process.stdin.close()
    if process.wait() != 0:
        raise RuntimeError("ffmpeg failed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--baseline", type=Path, help="v43 shader directory for A/B")
    parser.add_argument("--movie", type=Path, help="optional plan-view comparison MP4")
    args = parser.parse_args()
    adapter = wgpu.gpu.request_adapter_sync()
    device = adapter.request_device_sync()
    shaders = HERE.parent / "crates/aurora-render/src/shaders"
    versions = {"v43": args.baseline, "v44": shaders} if args.baseline else {"v44": shaders}
    runners, result = {}, {}
    for version, source in versions.items():
        wave = (source / "shoreward_wave.wgsl").read_bytes()
        run = travel.bind_kernel(device, source, wave.decode() + HEIGHT_PROBE)
        runners[version] = run
        result[version] = {"shoreward_wave_wgsl_sha256": hashlib.sha256(wave).hexdigest()}
        for title, strength in STRENGTHS.items():
            result[version][title] = {"strength": strength, "motion_by_offshore_metres": motion(run, strength, version == "v44"),
                                      "alongshore_crest_spans": segments(run, strength)}
    for title in STRENGTHS:
        spans = result["v44"][title]["alongshore_crest_spans"]["fixed_4_cm"]
        quartiles = spans["connected_length_p25_p50_p75_p90_m"]
        counts = {int(count) for count in spans["crest_count_histogram_frames"]}
        assert 0 in counts and max(counts) >= 4, (title, counts)
        assert 2. <= quartiles[1] <= 8. and quartiles[2] > quartiles[0], (title, quartiles)
        if args.baseline:
            previous = result["v43"][title]["alongshore_crest_spans"]["fixed_4_cm"]
            assert quartiles[1] < previous["connected_length_p25_p50_p75_p90_m"][1], title
    report = {
        "field": "Production WGSL weighted coastal elevation and analytic XY gradient in metres. Synthetic straight 1:16 bank. Unit wavelength setting, shared 4096 s clock. No foam, texture, offshore FFT summand or optical composition.",
        "motion_method": "48 s at 5 Hz. Regress gradient against time derivative at 72 profiles per distance: 4 bank orientations, 2 opposed EEP headings, 9 offsets alongshore over 32 m. Positive normal lag means landward; absolute 0 degrees means directly landward. Statistics pooled across profiles.",
        "segments_method": "40 s at 5 Hz, 5 m offshore on an east-facing inward normal, 64 m alongshore, 0.5 m sampling. Runs of adjacent above-threshold samples include clipped intervals at the edges. Threshold measures above-datum relief, not foam diameter or material coverage.",
        "adapter": dict(adapter.info), "versions": result,
    }
    args.output.write_text(json.dumps(report, indent=2)+"\n")
    if args.movie:
        if not args.baseline:
            parser.error("--movie requires --baseline")
        movie(args.movie, runners)


if __name__ == "__main__":
    main()
