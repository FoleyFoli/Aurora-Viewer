"""Measure matched native 320x192 waterline replays, at the standard camera."""

from __future__ import annotations
import argparse
import json
from pathlib import Path
import numpy as np

LUMA = np.array([0.2126, 0.7152, 0.0722], dtype=np.float32)


def read_frames(directory):
    w, h, grade = (directory / "layout.txt").read_text().splitlines()[0].split()
    files = sorted(directory.glob("frame-*.rgba32f"))
    if len(files) != 12 or (int(w), int(h)) != (320, 192):
        raise ValueError("Expected 12 original 320x192 numeric capture frames")
    frames = np.stack(
        [np.fromfile(p, dtype="<f4").reshape(3, int(h), int(w), 4) for p in files]
    )
    return frames, float(grade)


def display(x):
    return np.round(255 * np.clip(np.maximum(0, x) ** (1 / 2.2), 0, 1)).astype("u1")


def metric(values, mask):
    a = values[mask]
    return {
        "samples": int(a.size),
        "mean": float(np.mean(a)) if a.size else None,
        "p95": float(np.quantile(a, 0.95)) if a.size else None,
    }


def paths(t):
    return t[:, 0, :, :, :3], t[:, 1], t[:, 2, :, :, :3]


def camera_bed(grade):
    h, w = 192, 320
    eye = np.array([250.5, 244.5, 21.65])
    aim = np.array([256, 252, 20])
    norm = lambda v: v / np.linalg.norm(v)
    ahead = norm(aim - eye)
    rt = norm(np.cross(ahead, [0, 0, 1.0]))
    up = norm(np.cross(rt, ahead))
    x, y = np.meshgrid(np.arange(w) + 0.5, np.arange(h) + 0.5)
    ty = np.tan(np.radians(55 / 2))
    rays = (
        ahead
        + rt * (ty * (2 * x / w - 1) * w / h)[..., None]
        + up * (ty * (1 - 2 * y / h))[..., None]
    )
    div = rays[:, :, 2] - rays[:, :, 0] * grade
    u = (20 + (eye[0] - 256.0) * grade - eye[2]) / np.where(abs(div) > 1e-9, div, 1e-9)
    p = eye + rays * u[:, :, None]
    return p, (u > 0) & (p[:, :, 0] > 232) & (p[:, :, 0] < 280) & (p[:, :, 1] > 232) & (
        p[:, :, 1] < 280
    )


def compare(baseline, candidate, baseline_air, candidate_air):
    a, grade = read_frames(baseline)
    b, other_grade = read_frames(candidate)
    if grade != other_grade or a.shape != b.shape:
        raise ValueError(
            "Camera and bank geometry must match between the two captures."
        )
    old, ow, os = paths(a)
    new, nw, ns = paths(b)
    measured = ow[:, :, :, 2] - grade * ow[:, :, :, 0]
    water = ow[:, :, :, 3] > 0.5
    # Exclude the fixture's post, sky and points beyond its plane extents.
    p, bed = camera_bed(grade)
    valid = water & (nw[:, :, :, 3] > 0.5) & bed[None, :, :]
    post = ((p[:, :, 0] - 254.5) ** 2 + (p[:, :, 1] - 254) ** 2) < 0.75**2
    valid &= ~post[None, :, :]
    ydif = np.abs(display(new).astype("f4") - display(old).astype("f4")).max(axis=-1)
    olderr = np.abs(old - os).max(axis=-1)
    newerr = np.abs(new - ns).max(axis=-1)
    oldblue = (old[:, :, :, 2] - old[:, :, :, 0]) - (os[:, :, :, 2] - os[:, :, :, 0])
    newblue = (new[:, :, :, 2] - new[:, :, :, 0]) - (ns[:, :, :, 2] - ns[:, :, :, 0])
    visible_extent = (
        (ow[:, :, :, 0] > -5) & (ow[:, :, :, 0] < 6) & (abs(ow[:, :, :, 1]) < 1) & water
    )
    fronts = np.where(visible_extent, ow[:, :, :, 0], -100).max(axis=(1, 2))
    duration = 0.6
    vel = np.gradient(fronts, duration)
    bands = {
        "up_to_1cm": valid & (measured <= 0.01) & (measured >= -0.001),
        "1_to_5cm": valid & (measured > 0.01) & (measured <= 0.05),
        "5_to_15cm": valid & (measured > 0.05) & (measured <= 0.15),
        "deeper_than_50cm": valid & (measured > 0.50),
    }
    bands["retreat_under_3cm"] = (
        valid & (measured >= 0) & (measured <= 0.03) & (vel[:, None, None] < -0.025)
    )
    bands["advance_under_3cm"] = (
        valid & (measured >= 0) & (measured <= 0.03) & (vel[:, None, None] > 0.025)
    )
    data = {
        "grade": grade,
        "water_ownership_disagreements": int(
            np.count_nonzero(water != (nw[:, :, :, 3] > 0.5))
        ),
        "cross_shore_advancing_extent_m": fronts.tolist(),
        "samples": {},
    }
    for band, mask in bands.items():
        data["samples"][band] = {
            "v41_linear_RGB_distance_to_opaque_receiver": metric(olderr, mask),
            "v42_linear_RGB_distance_to_opaque_receiver": metric(newerr, mask),
            "v41_linear_blue_excess_vs_bed": metric(oldblue, mask),
            "v42_linear_blue_excess_vs_bed": metric(newblue, mask),
            "max_display_channel_change_8bit": metric(ydif, mask),
        }
    # Mirror the surveyed prop's above-water bounds through z=20; compare only
    # water-owned pixels, with an equally displaced neighbourhood for contrast.
    eye = np.array([250.5, 244.5, 21.65])
    ray = p - eye
    bounds = np.array([[254.32, 253.82, 18.3], [254.68, 254.18, 20.0]])
    ints = (bounds[:, None, None, :] - eye) / np.where(abs(ray) > 1e-8, ray, 1e-8)
    ray_lo = ints.min(axis=0).max(axis=-1)
    ray_hi = ints.max(axis=0).min(axis=-1)
    footprint = (ray_lo < ray_hi) & (ray_hi > 0)
    postmask = footprint[None, :, :] & water & (nw[:, :, :, 3] > 0.5)
    flank = (
        np.roll(footprint, 8, axis=1) | np.roll(footprint, -8, axis=1)
    ) & ~footprint
    surround = flank[None, :, :] & water & (nw[:, :, :, 3] > 0.5)
    data["reflected_post_unwarped_footprint"] = {
        "samples": int(postmask.sum()),
        "v41_average_luma_difference_to_flanks": (
            float(abs((old @ LUMA)[postmask].mean() - (old @ LUMA)[surround].mean()))
            if postmask.any() and surround.any()
            else None
        ),
        "v42_average_luma_difference_to_flanks": (
            float(abs((new @ LUMA)[postmask].mean() - (new @ LUMA)[surround].mean()))
            if postmask.any() and surround.any()
            else None
        ),
        "maximum_display_channel_change": metric(ydif, postmask),
    }
    dry = (~water) & (nw[:, :, :, 3] < 0.5) & bed[None, :, :]
    raincent = display(ns).astype("f4") - display(os).astype("f4")
    # Dry-side changes at previously wet elevations include the two versions' wet ground optics.
    data["uncovered_below_rest_level"] = metric(
        np.abs(raincent).max(axis=-1),
        dry & (p[None, :, :, 2] < 20) & (p[None, :, :, 2] > 19.8),
    )
    if baseline_air or candidate_air:
        controls = {}
        for version, directory in ((41, baseline_air), (42, candidate_air)):
            if directory is not None:
                frames, _ = read_frames(directory)
                controls[version] = frames[:, 2, :, :, :3]
        # Keep only samples where the ray intersects the actual plane and the grid did not cover it.
        # The post can occlude the plane farther along this sightline; exclude it by its projected ray cone.
        ray = p - np.array([250.5, 244.5, 21.65])
        rxy = ray[:, :, :2]
        post_xy = np.array([254.5 - 250.5, 254.0 - 244.5])
        u = np.clip(
            (rxy * post_xy).sum(axis=2) / np.maximum((rxy * rxy).sum(axis=2), 1e-12),
            0,
            1,
        )
        may_be_post = np.linalg.norm(rxy * u[:, :, None] - post_xy, axis=2) < 0.4
        exposed = (
            dry
            & (~may_be_post[None, :, :])
            & (p[None, :, :, 2] < 20.0 - 0.002)
            & (p[None, :, :, 2] >= 19.8)
        )
        for v, col in [(41, os), (42, ns)]:
            if v not in controls:
                continue
            tag = f"v{v}"
            air = controls[v]
            data[tag + "_exposed_air_relative_max_channel"] = metric(
                np.abs(col - air).max(axis=-1), exposed
            )
            blue = (col[:, :, :, 2] - col[:, :, :, 0]) - (
                air[:, :, :, 2] - air[:, :, :, 0]
            )
            data[tag + "_exposed_air_relative_blue_excess"] = metric(blue, exposed)
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument(
        "--baseline-air", type=Path, help="baseline air-only lighting/fog control"
    )
    parser.add_argument(
        "--candidate-air", type=Path, help="candidate air-only lighting/fog control"
    )
    args = parser.parse_args()
    result = compare(
        args.baseline, args.candidate, args.baseline_air, args.candidate_air
    )
    args.output.write_text(json.dumps(result, indent=2, allow_nan=False) + "\n")
    print(f"Wrote {args.output}")


if __name__ == "__main__":
    main()
