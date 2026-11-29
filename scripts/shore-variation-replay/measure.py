"""Measure shore-material repetition in matched draws from two Aurora source trees."""

import argparse
import hashlib
import json
from pathlib import Path

import numpy as np
from gpu import Device, Material, comparison_inputs

# Local maxima of the reference coast survey, sampled at 8 Hz at x=.19, y=.000625 m.
# The same first twelve arrivals are used for every material.
CRESTS = [
    4,
    8.875,
    12.875,
    16.25,
    19.125,
    23.375,
    27.875,
    30.625,
    34.125,
    38.375,
    43.375,
    48.625,
]
BASE = dict(length=64.0, ylow=-32.0, cross_extent=0.675, age=0.12)
WIDTH, HEIGHT = 4096, 48


def shared_phase(elapsed):
    return -1.0 - elapsed % 4096.0


def equal_mass_overlap(a, b):
    a = a / a.sum()
    b = b / b.sum()
    return float(np.minimum(a, b).sum())


def score(a):
    mass = a.sum(axis=0)
    # Fractional amplitude of the Fourier coefficient at 1 cycle per 2 metres;
    # normalized by the DC term. One impulse per 2 metres would score 1.
    osc = np.exp(2j * np.pi * np.arange(len(mass)) / (2.0 * WIDTH / BASE["length"]))
    coherence = float(abs(np.dot(mass, osc)) / mass.sum())
    c = a - a.mean(axis=1, keepdims=True)
    lag = int(WIDTH * 2.0 / BASE["length"])
    left, right = c[:, :-lag], c[:, lag:]
    corr = float(np.sum(left * right) / np.sqrt(np.sum(left**2) * np.sum(right**2)))
    return [float(a.mean()), coherence, corr]


def numbers(x):
    x = np.array(x)
    return {
        name: np.asarray(getattr(np, name)(x, axis=0)).tolist()
        for name in ("mean", "min", "max")
    }


def mask(m, t, **kwargs):
    opts = {**BASE, **kwargs}
    return m.render(WIDTH, HEIGHT, t, **opts)[:, :, :2].astype("f4")


def run(m):
    prev = None
    scores = []
    overlap = []
    for t in CRESTS:
        a = mask(m, shared_phase(t))
        assert np.all(np.isfinite(a)) and (a >= 0).all() and (a <= 1.0001).all()
        scores.append([score(a[:, :, i]) for i in range(2)])
        if prev is not None:
            overlap.append(
                [equal_mass_overlap(a[:, :, i], prev[:, :, i]) for i in range(2)]
            )
        prev = a

    # Near and far checks use the same metres-per-pixel along and across the strip.
    probes = dict(length=12.0, ylow=-6.0, cross_extent=0.675, age=0.12)

    def strip(t, **opts):
        return m.render(768, 48, t, **{**probes, **opts})[:, :, :2].astype("f4")

    orientations = list(np.arange(8) * np.pi / 4)
    shifted = []
    age = []
    for angle in orientations:
        raw = strip(shared_phase(4.0), theta=angle)
        moved = strip(shared_phase(4.0), theta=angle, origin=(256.0, -256.0))
        err = abs(moved - raw)
        shifted.append([float(err.mean()), float(err.max())])
        expired = strip(shared_phase(4.0), theta=angle, age=1.0)
        age.append(float(expired.max()))
    raw = strip(shared_phase(4.0))
    # Advance by one 60Hz frame throughout 54s. Signed half-cycle/runover
    # tests use the actual float32 clock values, and include the exact wrap.
    time_changes = []
    for t in list(np.arange(0, 54.0, 0.25)) + [2048.0 - 1 / 120.0, 4096.0 - 1 / 120.0]:
        delta = abs(strip(shared_phase(t)) - strip(shared_phase(t + 1.0 / 60.0)))
        time_changes.append([float(delta.mean()), float(delta.max())])
    wraps = {}
    for t in [2048.0, 4096.0]:
        d = abs(strip(shared_phase(t - 0.0005)) - strip(shared_phase(t + 0.0005)))
        wraps[str(t)] = {
            "mean_change_over_one_ms": float(d.mean()),
            "maximum_change_over_one_ms": float(d.max()),
        }

    # Crop a wide render to simulate a shifted camera sampling the same world points.
    wide = m.render(
        1536,
        48,
        shared_phase(7.5),
        length=24.0,
        ylow=-12.0,
        cross_extent=0.675,
        age=0.12,
    )[:, :, :2]
    cropped = strip(shared_phase(7.5), ylow=-3.0)
    slide_err = abs(wide[:, 576:1344].astype("f4") - cropped)
    # The primary clocks have fixed periods on the live 4096-second cycle.
    # Their companion clocks should diversify a layout that revisits a layer.
    roots = np.sqrt(9.81 * np.array([0.16464409, 0.2097014, 0.3075316]))
    rounded = np.floor(roots * 4096 / (2 * np.pi) + 0.5)
    periods = 4096 / np.diff(rounded)
    repeated = {}
    for period in periods:
        pairs = []
        for t in (4.0, 16.25, 34.125):
            a = mask(m, shared_phase(t))
            b = mask(m, shared_phase(t + period))
            pairs.append([equal_mass_overlap(a[:, :, i], b[:, :, i]) for i in range(2)])
        repeated[f"{period:.6f}"] = numbers(pairs)

    # Native lip/return/deposit weights against the controlled bank in the
    # camera view. See original per-frame values for gaps and local peaks.
    integrated = []
    for t in np.arange(2.5, 14.501, 0.25):
        a = m.render(384, 240, shared_phase(t), mode=1, aspect=1.6)[:, :, :3].astype(
            "f4"
        )
        integrated.append(
            [float(t), *a.mean(axis=(0, 1)).tolist(), float(a.max(axis=2).mean())]
        )
    assert np.isfinite(integrated).all()

    coastline = []
    for offset in range(-28, 29, 8):
        samples = []
        for t in np.arange(2.5, 48.5, 0.75):
            a = m.render(
                192, 120, shared_phase(t), mode=1, aspect=1.6, camera_along=offset
            )[:, :, :3].astype("f4")
            samples.append([*a.mean(axis=(0, 1)).tolist(), float(a.max(axis=2).mean())])
        coastline.append(np.mean(samples, axis=0).tolist())
    # The perspective views can alias the artwork when camera spacing matches
    # its placement scale. Integrate every point along the same 64 m bank.
    world_masks = []
    for t in np.arange(2.5, 48.5, 0.75):
        a = m.render(2048, 128, shared_phase(t), mode=2, length=64.0, ylow=-32.0)[
            :, :, :3
        ].astype("f4")
        world_masks.append([*a.mean(axis=(0, 1)).tolist(), float(a.max(axis=2).mean())])
    return {
        "uniform_plan_integrated_lip_return_deposit_total": np.mean(
            world_masks, axis=0
        ).tolist(),
        "uniform_plan_62_samples_t0_2_5s_step_0_75s_lip_return_deposit_total": world_masks,
        "equal_mass_overlap_after_one_complete_primary_beat": repeated,
        "camera_view_frames_t_then_lip_return_deposit_total_mask_mean": integrated,
        "eight_nearby_cameras_lip_return_deposit_total": coastline,
        "eight_nearby_cameras_average_lip_return_deposit_total": np.mean(
            coastline, axis=0
        ).tolist(),
        "camera_view_average_lip_return_deposit_total": np.mean(
            np.array(integrated)[:, 1:], axis=0
        ).tolist(),
        "scores_per_arrival_by_lip_ebb_then_coverage_grid_coherence_lag2m": scores,
        "scores_summary": numbers(scores),
        "successive_equal_mass_overlap_summary": numbers(overlap),
        "successive_equal_mass_overlap": overlap,
        "rebase_8_offshore_directions_mean_peak": shifted,
        "expired_peak": max(age),
        "two_identical_renders_bitwise_equal": bool(
            np.array_equal(raw, strip(shared_phase(4.0)))
        ),
        "shifted_camera_common_crop_maximum_error": float(slide_err.max()),
        "mean_temporal_change_over_218_sampled_sixtieths": numbers(time_changes),
        "signed_clock_seams": wraps,
    }


def main():
    p = argparse.ArgumentParser(__doc__)
    p.add_argument("baseline", type=Path)
    p.add_argument("candidate", type=Path)
    p.add_argument("output", type=Path)
    a = p.parse_args()
    device = Device()
    result = {
        "scope": "Distance-calibrated straight-bank material replay. Both versions use the production wave field, signed synchronized phase and native atlas sample functions; the strip pins film age, cross-shore coordinate and requested width to measure layout independently of moving waves and varying foam supply. Camera plate uses a simplified planar bank and neutral lighting.",
        "adapter": dict(device.adapter.info),
        "fixture": {
            "uniform_camera": "64 × 4 m straight test bank, 2048 × 128 pixels, x from −1.6 m to +2.4 m. Look straight down. Advancing, returning, stranded and their per-pixel maximum before lighting. Eight perspective cameras spaced 8 m can sample patchy coverage unevenly.",
            "shader_stage_sha256": hashlib.sha256(
                Path(__file__).with_name("stage.wgsl").read_bytes()
            ).hexdigest(),
            **BASE,
            "world_metres_per_alongshore_pixel": BASE["length"] / WIDTH,
            "resolution": [WIDTH, HEIGHT],
            "input_width_m": 0.46,
            "shelter": 175,
            "shelter_scale": 255,
            "grade": 0.125,
            "shared_clock_period_s": 4096,
            "crest_times_s": CRESTS,
        },
        "metrics": {
            "grid_coherence": "Modulus of the alongshore coverage Fourier coefficient at the old 2 m spacing divided by total mass.",
            "lag2m": "Lag-2 m normalized cross-correlation of actual 2D coverage after removing the mean along each cross-shore row.",
            "overlap": "Sum of per-pixel minima after normalizing each arrival to unit total mass. Includes the whole strip, no displacement or re-alignment.",
            "coverage": "Mean of the linear sampled mask at fixed requested cross-shore scale and age, before lighting or wave activity.",
        },
    }
    entries = comparison_inputs(a.baseline, a.candidate)
    for name, src in entries:
        m = Material(device, src)
        entry = run(m)
        paths = list((src / "assets/ocean-foam").glob("*.rgba8"))
        paths += [
            src / "crates/aurora-render/src/shaders" / x
            for x in ["common.wgsl", "shoreward_wave.wgsl", "env.wgsl"]
        ]
        entry["sha256"] = {
            str(f.relative_to(src)): hashlib.sha256(f.read_bytes()).hexdigest()
            for f in sorted(paths)
        }
        result[name] = entry
        print(
            name,
            "2 m shift correlations",
            np.array(entry["scores_summary"]["mean"])[:, 2],
            "successive crest overlaps",
            entry["successive_equal_mass_overlap_summary"]["mean"],
            "mean dry and wet combined mask",
            entry["uniform_plan_integrated_lip_return_deposit_total"][3],
            flush=True,
        )

    old = result[entries[0][0]]
    new = result[entries[1][0]]
    base_lag = np.asarray(old["scores_summary"]["mean"])[:, 2]
    current_lag = np.asarray(new["scores_summary"]["mean"])[:, 2]
    wet_dry_ratio = (
        new["uniform_plan_integrated_lip_return_deposit_total"][3]
        / old["uniform_plan_integrated_lip_return_deposit_total"][3]
    )
    checks = {
        "adjacent_arrivals_advance_and_return_overlap_below_80_percent": max(
            new["successive_equal_mass_overlap_summary"]["mean"]
        )
        < 0.8,
        "two_metre_lag_correlation_below_half_the_v40_value": bool(
            np.all(abs(current_lag) < 0.5 * base_lag)
        ),
        "total_moving_and_stranded_mean_within_25_percent_of_v40": 0.75
        < wet_dry_ratio
        < 1.25,
        "expired_material_has_zero_coverage": new["expired_peak"] == 0.0,
        "repeat_draws_and_shifted_camera_crop_match": new[
            "two_identical_renders_bitwise_equal"
        ]
        and new["shifted_camera_common_crop_maximum_error"] < 0.001,
    }
    result["checks"] = checks
    a.output.write_text(json.dumps(result, indent=2) + "\n")
    if not all(checks.values()):
        raise SystemExit("Shoreline regression check failed: " + str(checks))


if __name__ == "__main__":
    main()
