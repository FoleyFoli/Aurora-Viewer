#!/usr/bin/env python3
"""Check the continuity of a breaking wave's actual WGSL slope across survey cells.

Run from the source kit with numpy, wgpu-py 0.31 and a WebGPU adapter:
    python scripts/test-shore-grid-seams.py --baseline <v44_shader_directory> --output grid.json
The baseline is optional. All lengths are metres and all angles are radians.
"""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path

import numpy as np
import wgpu


spec = importlib.util.spec_from_file_location("shore_probe", Path(__file__).with_name("test-shore-travel.py"))
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)
PHASES = [0.5, 3.5, 8.0, 12.0, 18.0, 25.0, 41.0]
OFFSETS = [0.001, 0.01]


def chart(shape):
    field = probe.bank(np.array([1., 0.]))
    y, x = (np.mgrid[:128, :128] + 0.5) * 4.0
    if shape == "island":
        distance = np.hypot(x-252., y-248.) - 18.
    elif shape == "two_banks":
        distance = np.minimum(np.hypot(x-185., y-248.) - 29., np.hypot(x-289., y-260.) - 16.)
    else:
        distance = 256.-x
    field[65:, :, 0] = 20.-distance/16.
    packed = np.rint(np.clip(64.-distance, 0., 127.99)*128.).astype(np.uint32)
    field[65:, :, 3] = ((packed << 8) | 255).astype(np.float32)
    return field


def points(shape):
    samples = []
    for radius in (4., 8., 16., 24., 32., 44.):
        for angle in np.arange(32)*np.pi/16:
            radial = np.array([np.cos(angle), np.sin(angle)])
            if shape == "island":
                point = [252., 248.] + (radius+18.) * radial
            elif shape == "two_banks":
                point = [185., 248.] + (radius+29.) * radial
            else:
                point = np.array([256.-radius, 256.+36*np.sin(angle)])
            for axis in (0, 1):
                # Check both the original knot lattice and the cell-centred cubic.
                for grid_offset in (0., 2.):
                    edge = point.copy()
                    edge[axis] = 4*round((edge[axis]-grid_offset)/4.)+grid_offset
                    edge[1-axis] += 0.335
                    for t in PHASES:
                        for eps in OFFSETS:
                            for side in (-1., 1.):
                                p = edge.copy()
                                p[axis] += side*eps
                                samples.append(probe.sample(p, -1.-t))
    return samples


def measure(run, shape, rows):
    atlas = chart(shape)
    results = [run(atlas, rows[i:i+40000]) for i in range(0, len(rows), 40000)]
    field = np.concatenate(results)[:,0,:].reshape(-1,2,2,4)
    delta = field[:,:,1,:] - field[:,:,0,:]
    # Differences across a continuous sloping region shrink linearly with
    # the sampling distance. Extrapolate the change to zero pixel width.
    slope_jump = np.linalg.norm((10*delta[:,0,1:3]-delta[:,1,1:3])/9., axis=1)
    slope_delta = np.linalg.norm(delta[:,0,1:3], axis=1)
    return {
        "edge_phase_pairs": len(field),
        "p95_extrapolated_slope_step": float(np.quantile(slope_jump, .95)),
        "max_extrapolated_slope_step": float(slope_jump.max()),
        "max_slope_difference_2mm_apart": float(slope_delta.max()),
    }, field[:,0,:,0].mean(axis=1), slope_delta


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--baseline", type=Path)
    ap.add_argument("--output", type=Path)
    args = ap.parse_args()
    shaders = Path(__file__).resolve().parents[1]/"crates/aurora-render/src/shaders"
    adapter = wgpu.gpu.request_adapter_sync()
    device = adapter.request_device_sync()
    dirs = {"current": shaders}
    if args.baseline:
        dirs["reference"] = args.baseline
    runs = {key: probe.bind_kernel(device, path) for key,path in dirs.items()}
    report = {
        "scope": "Production coastal elevation and XY slope isolated from mesh, reflected radiance and offshore FFT. Curved banks use quantized signed distance on the same 4 m grid as the viewer. The two-bank sample set includes their distance-field medial axis.",
        "method": "For each of 32 angles, six nominal water distances, two axes, two knot lattices and seven phases, compare slopes across +/-1 and +/-10 mm and extrapolate to zero spacing. Residual includes finite precision and curvature. Straight-bank and open-water controls use identical wave settings.",
        "adapter": dict(adapter.info),
        "sha256": {key: hashlib.sha256((path/"shoreward_wave.wgsl").read_bytes()).hexdigest() for key,path in dirs.items()},
        "profiles": {},
    }
    for shape in ("straight", "island", "two_banks"):
        rows = points(shape)
        results = {key:measure(run, shape, rows) for key,run in runs.items()}
        metrics = {key:rec[0] for key,rec in results.items()}
        if args.baseline:
            diff = abs(results["current"][1] - results["reference"][1])
            metrics["height_difference_m"] = {"p95":float(np.quantile(diff,.95)), "max":float(diff.max())}
            worst = int(np.argmax(results["reference"][2]))
            left, right = np.asarray(rows[4*worst:4*worst+2])
            metrics["same_pair_at_worst_reference_edge"] = {
                "center_xy_m": ((left[:2]+right[:2])/2.).tolist(),
                "offset_xy_m": ((right[:2]-left[:2])/2.).tolist(),
                "wave_state_clock": float(left[2]),
                "slope_difference_2mm_apart": {key:float(result[2][worst]) for key,result in results.items()},
            }
        report["profiles"][shape] = metrics
    assert report["profiles"]["island"]["current"]["max_extrapolated_slope_step"] < 0.00002
    assert report["profiles"]["two_banks"]["current"]["p95_extrapolated_slope_step"] < 0.00002
    assert report["profiles"]["two_banks"]["current"]["max_extrapolated_slope_step"] < 0.001
    # Flat FFT sea farther than all surveyed coastal support has no added shore component.
    offshore = runs["current"](chart("straight"), [
        probe.sample([256.-d,y],-1.-t) for d in (75.,90.,120.) for y in (202.,255.,321.) for t in PHASES
    ])
    report["open_water_max_coastal_height_or_slope"] = float(abs(offshore[:,0,:3]).max())
    assert report["open_water_max_coastal_height_or_slope"] < 1e-7
    if args.baseline:
        # The packet envelope now follows local water coordinates offshore. The
        # datum line and dry-side run-up still share the reference projection.
        # Continue reporting the height difference for the whole wet shelf above.
        straight = chart("straight")
        runup = [probe.sample([256.+inland, y], -1.-t) for inland in (0.,.5,2.,4.,6.)
                 for y in (221.4,253.1,278.3,290.) for t in PHASES]
        difference = abs(runs["current"](straight,runup)[:,0,0] - runs["reference"](straight,runup)[:,0,0])
        report["straight_runup_max_height_difference_m"] = float(difference.max())
        assert report["straight_runup_max_height_difference_m"] < 1e-5
    text = json.dumps(report, indent=2) + "\n"
    if args.output:
        args.output.write_text(text)
    else:
        print(text, end="")


if __name__ == "__main__":
    main()
