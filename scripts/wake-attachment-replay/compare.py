"""Reproduce the v34 and v35 comparison using an extracted kit for each version."""

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

import numpy as np
from export import run
from PIL import Image
from plate import poster, video

HERE = Path(__file__).resolve().parent


def arrays(run_dir, speed):
    pose = np.fromfile(run_dir / f"poses-{speed}.bin", "<f4").reshape(-1, 6)
    rows = np.fromfile(run_dir / f"events-{speed}.bin", "<f4").reshape(-1, 12)
    return pose, np.split(rows, np.cumsum(pose[:, 5].astype(int)))[:-1]


def verify_native(work):
    frames, records = 0, 0
    for speed in (7, 21):
        poses, events = arrays(work / "v34", speed)
        for label in ("v35", "fallback"):
            pp, ee = arrays(work / label, speed)
            np.testing.assert_array_equal(poses[:, :5], pp[:, :5])
            for name in ("spectrum.bin", f"heel-{speed}.bin"):
                assert (work / "v34" / name).read_bytes() == (
                    work / label / name
                ).read_bytes()
            for before, candidate in zip(events, ee, strict=True):
                if label == "fallback":
                    neutral = before.copy()
                    neutral[neutral[:, 9] == 10, 2] = (
                        0  # candidate kind-10 ABI repurposes the old Z
                    )
                    np.testing.assert_array_equal(neutral, candidate)
                else:
                    np.testing.assert_array_equal(
                        before[before[:, 9] == 9], candidate[candidate[:, 9] == 9]
                    )
        frames += len(poses)
        records += sum(map(len, events))
    return {
        "pose_pairs": frames,
        "fallback_records_equal_with_kind10_z_normalized": records,
    }


def excursion(samples):
    # All counts have the same denominator unless a shader reports that a
    # particular wing has been intentionally removed. Also count absent geometry
    # and any lack of an intersection in the independently displayed mesh.
    data, counts = (
        [[], []],
        {
            "possible": 0,
            "dry_half": 0,
            "no_reference": 0,
            "full": 0,
            "partial": 0,
            "bounds": 0,
        },
    )
    for before, after in zip(*samples, strict=True):
        if not (before["mph"] == 21 and 62 <= before["frame"] <= 108):
            continue
        assert before["frame"] == after["frame"]
        for left, right in zip(before["contacts"], after["contacts"], strict=True):
            assert left["side"] == right["side"]
            bits = max(0, right["word"] - 1)
            ends = [bits & 0xFFF, bits >> 12]
            counts[
                "partial" if 2048 in ends else "full" if right["word"] else "bounds"
            ] += 1
            for idx, (a, b) in enumerate(
                zip(left["errors_m"], right["errors_m"], strict=True)
            ):
                if idx in (0, 20, 40):
                    continue
                counts["possible"] += 1
                if ends[int(idx > 20)] == 2048:
                    assert right["life"][idx] == 0.0
                    counts["dry_half"] += 1
                    continue
                if a is None or b is None:
                    counts["no_reference"] += 1
                    continue
                for col, error in zip(data, (a, b)):
                    col.append(error * 100)
    assert (
        len(data[0]) > 0
        and counts["possible"]
        == len(data[0]) + counts["no_reference"] + counts["dry_half"]
    )
    return dict(
        counts=counts,
        paired=len(data[0]),
        **{
            label: {
                "rms_cm": float(np.sqrt(np.mean(np.square(xs)))),
                "p95_abs_cm": float(np.quantile(np.abs(xs), 0.95)),
            }
            for label, xs in zip(("v34", "v35"), data)
        },
    )


def compare(work, out):
    meta = verify_native(work)
    snapshots = [
        json.loads((work / version / "probe.json").read_text())
        for version in ("v34", "v35")
    ]
    samples = [row["samples"] for row in snapshots]
    stats = excursion(samples)
    for metric in ("rms_cm", "p95_abs_cm"):
        assert stats["v35"][metric] < stats["v34"][metric]
    diffs = {}
    for name in ["21-085", "reverse-21-085", "7-130", "21-230"]:
        images = [
            np.asarray(
                Image.open(work / label / "images" / f"{name}.png"), dtype=np.int16
            )
            for label in ("v34", "v35", "fallback")
        ]
        before, candidate, fallback = images
        delta = np.abs(before - fallback)
        assert delta.max() == 0, ("missing-mesh control", name, delta.max())
        changed = np.max(np.abs(before - candidate), axis=-1)
        diffs[name] = {
            "fallback_max_delta": int(delta.max()),
            "changed_at_least_8_of_255": int((changed >= 8).sum()),
        }
        if name == "21-230":
            assert changed.max() == 0
    result = {
        "conditions": "Six-metre replay mesh on the prescribed 21 mph course and broad swell. Controlled sky, 5 degree sun. Not a grid or desktop GPU capture.",
        "method": "Read the production WGSL sheet root at the displaced, wake-inclusive water height. Against the displayed triangles independently solve for the outermost horizontal hit at the same longitudinal station and height. Thirty-eight off-anchor probes per side per frame. Signed positive is outside the hull. Compare only locations shared by the two versions. Known omitted half-sheets are counted separately.",
        "software_adapter": snapshots[1]["adapter"],
        "pose_hz": 60,
        "capture_hz": 15,
        "turn_frames": [62, 108],
        "native": meta,
        "turn": stats,
        "image_controls": diffs,
    }
    example = []
    for version in samples:
        row = next(x for x in version if x["mph"] == 21 and x["frame"] == 85)
        example.append({str(c["side"]): c["errors_m"] for c in row["contacts"]})
    result["frame85_center_lateral_cm"] = {
        key: {side: 100 * vals[20] for side, vals in val.items()}
        for key, val in zip(("v34", "v35"), example)
    }
    (out / "Waterline-v35.json").write_text(json.dumps(result, indent=2) + "\n")
    poster(work, out, stats, example)
    video(work, out, samples[1])
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path, required=True, help="v34 source root")
    parser.add_argument(
        "--source", type=Path, default=HERE.parents[1], help="v35 source root"
    )
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    work, out = args.work.resolve(), args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    for label, src in [
        ("v34", args.baseline.resolve()),
        ("v35", args.source.resolve()),
        ("fallback", args.source.resolve()),
    ]:
        dest = work / label
        run(src, dest, fitted=label == "v35")
        env = os.environ | {
            "WATER_REPLAY_SOURCE": str(src),
            "WATER_REPLAY_WORK": str(dest),
            "WATER_REPLAY_BASE": str(src / "scripts/wake-contact-replay/baseline-v33"),
        }
        env.pop("WATER_REPLAY_OPTICS", None)
        cmd = [sys.executable, str(HERE / "render.py")]
        if label == "fallback":
            cmd.append("--controls")
        subprocess.run(cmd, env=env, check=True)
    compare(work, out)
