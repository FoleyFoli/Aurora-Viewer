#!/usr/bin/env python3
"""Evaluate a local /watercapture ZIP with the shipping coastal wave shader.

From the source folder, run:
  python scripts/replay-water-capture.py /path/to/Aurora-Water-....zip
  python scripts/replay-water-capture.py capture.zip --uv .52 .48 --csv coast.csv

The default evaluates a 16 m square centred on the camera target. --uv intersects
the captured camera ray with the mean water plane (top-left origin). --point
accepts exact water-source coordinates. --level overrides the patch's water datum.
Only the recorded phase is evaluated. Values describe the coastal contribution
to the water surface and its world slopes. Reflections, screen colour, the open
FFT sea, moving objects and subsequent simulator updates are not captured.
Requires numpy, wgpu-py 0.31 and a WebGPU adapter.
"""
import argparse
import csv
import importlib.util
import json
from pathlib import Path
import zipfile

import numpy as np
import wgpu

ROOT = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("shore_travel", ROOT / "test-shore-travel.py")
TRAVEL = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(TRAVEL)

# One vec4 per input field, matching the reusable native dispatcher's 12 floats.
PROBE = """
struct Input { position:vec4f, state:vec4f, rotations:vec4f }
@group(0) @binding(0) var<storage,read> probes:array<Input>;
@group(0) @binding(1) var atlas:texture_2d<f32>;
@group(0) @binding(2) var<storage,read_write> values:array<mat4x4f>;
@compute @workgroup_size(64) fn measure(@builtin(global_invocation_id) id:vec3u) {
    if(id.x>=arrayLength(&probes)){return;}
    let p=probes[id.x];
    let c=shoreward_directed_sample(atlas,p.position.xy,p.position.z,p.state.xy,p.position.w,shore_approach(p.rotations,p.state));
    let head=c.weight.x*c.surface.x;
    let slope=c.weight.x*c.surface.yz+c.surface.x*c.weight.yz;
    values[id.x][0]=vec4f(head,slope,c.weight.x);
    values[id.x][1]=vec4f(c.distance,c.distance_gradient,c.transmission.x);
    values[id.x][2]=c.corner;
}
"""


def load(path):
    with zipfile.ZipFile(path) as archive:
        if archive.getinfo("frame.json").file_size > 32768:
            raise ValueError("oversized water capture metadata")
        meta = json.loads(archive.read("frame.json"))
        if meta.get("kind") != "aurora-shore" or meta["schema"] != 1:
            raise ValueError("unsupported capture format")
        w, h = meta["atlas_width"], meta["atlas_rows"]
        # 128 columns, the coarse survey and a maximum of 512 padded rock tiles.
        if w != 128 or not 321 <= h <= 721 or archive.getinfo("shore.rgba32f").file_size != w*h*16:
            raise ValueError("invalid shore atlas dimensions")
        atlas = np.frombuffer(archive.read("shore.rgba32f"), dtype="<f4").reshape(h, w, 4)
    return meta, atlas


def point_on_sheet(meta, uv, level):
    view = np.asarray(meta["view_columns"]).T
    eye = np.linalg.solve(view, [0, 0, 0, 1])[:3]
    projection = np.asarray(meta["projection_columns"]).T
    ndc = [2*uv[0]-1, 1-2*uv[1], .5, 1]
    point = np.linalg.solve(projection @ view, ndc)
    direction = point[:3]/point[3]-eye
    if abs(direction[2]) < 1e-10 or (level-eye[2])/direction[2] <= 0:
        raise ValueError("camera ray misses the forward water plane; choose another --uv or use --point")
    return (eye + direction*((level-eye[2])/direction[2]))[:2]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("capture", type=Path)
    position = parser.add_mutually_exclusive_group()
    position.add_argument("--uv", nargs=2, type=float, metavar=("U", "V"))
    position.add_argument("--point", nargs=2, type=float, metavar=("X", "Y"))
    parser.add_argument("--level", type=float)
    parser.add_argument("--radius", type=float, default=8., help="half width in metres, at most 64")
    parser.add_argument("--step", type=float, default=.25, help="distance between probes in metres, at least .125")
    parser.add_argument("--csv", type=Path)
    parser.add_argument("--shaders", type=Path, default=ROOT.parent/"crates/aurora-render/src/shaders",
                        help="evaluate with this kit's shader or compare a different revision")
    args = parser.parse_args()
    m, atlas = load(args.capture)
    planes = m.get("water_planes_xywh_level", [])
    def datum(p):
        return next((h for x, y, w, dy, h in planes if x <= p[0] < x+w and y <= p[1] < y+dy), m["main_level"])
    center = np.array(args.point if args.point is not None else m["target"][:2], dtype=float)
    level = args.level if args.level is not None else (datum(center) if planes else m["target_level"])
    if args.uv is not None:
        if not all(0 <= x <= 1 for x in args.uv):
            parser.error("--uv is between 0 and 1")
        if planes and args.level is None:
            # The ray can cross distinct adjacent water heights. Keep only hits
            # inside the plane that supplied that height, then take the nearest.
            candidates = []
            for h in sorted(set(p[4] for p in planes)):
                try:
                    point = point_on_sheet(m, args.uv, h)
                except ValueError:
                    continue
                if any(x <= point[0] < x+w and y <= point[1] < y+dy and ph == h for x,y,w,dy,ph in planes):
                    candidates.append((np.linalg.norm(np.r_[point,h]-m["eye"]), h, point))
            if candidates:
                _, level, center = min(candidates, key=lambda c:c[0])
            else:
                parser.error("ray misses the captured region water planes; choose a different position or explicit --level")
        else:
            center = point_on_sheet(m, args.uv, level)
    if not 0 <= args.radius <= 64 or not .125 <= args.step <= 64:
        parser.error("--radius or --step out of range")
    d = np.arange(-int(args.radius/args.step), int(args.radius/args.step)+1)*args.step
    x, y = np.meshgrid(center[0]+d, center[1]+d)
    rows = np.zeros((x.size, 12), dtype=np.float32)
    levels = np.full(x.shape, level, dtype=np.float32)
    if planes and args.level is None:
        levels.fill(m["main_level"])
        for px, py, w, dy, h in planes:
            levels[(x >= px) & (x < px+w) & (y >= py) & (y < py+dy)] = h
    rows[:, :4] = np.column_stack([x.ravel(), y.ravel(), levels.ravel(), np.full(x.size, m["swell_length"])])
    rows[:, 4:8] = m["macro_state"]
    rows[:, 8:] = m["macro_rotations"]
    shader = (args.shaders/"shoreward_wave.wgsl").read_text()
    device = wgpu.gpu.request_adapter_sync().request_device_sync()
    run = TRAVEL.bind_kernel(device, args.shaders, shader + PROBE)
    # Keep buffers within WebGPU's minimum binding-size/dispatch limits.
    field = np.concatenate([run(atlas, batch) for batch in np.array_split(rows, (len(rows)+65535)//65536)])
    if not np.isfinite(field).all():
        raise ValueError("the shoreline probe produced non-finite data")
    columns = ["x_m","y_m","coast_height_m","slope_x","slope_y","weight","distance_m",
               "distance_gradient_x","distance_gradient_y","transmission","rock_support","rock_outward_x","rock_outward_y","rock_loss","level_m"]
    values = np.column_stack([rows[:, :2], field[:, :3, :].reshape(x.size, 12), levels.ravel()])
    if args.csv:
        with args.csv.open("w", newline="") as output:
            writer = csv.writer(output)
            writer.writerow(columns)
            writer.writerows(values)
    peak = np.linalg.norm(values[:, 3:5], axis=1).argmax()
    ox, oy, extent, arrival = atlas[64, 0]
    status = "inactive survey" if extent <= 0 or arrival <= 0 else (
        "center outside survey" if not (ox < center[0] < ox+extent and oy < center[1] < oy+extent) else
        ("active coastal contribution" if np.any(values[:,5]>0) else "inside survey with zero coastal contribution"))
    print(json.dumps({"status":status, "center_m": center.tolist(), "level_m":level, "sample_count":len(rows),
        "captured_shore_atlas_header":atlas[64, 0].tolist(), "captured_macro_state":m["macro_state"],
        "active_survey_fraction":float((values[:, 5] > 0).mean()),
        "maximum_coastal_slope":dict(zip(columns,map(float,values[peak])))}, indent=2))


if __name__ == "__main__":
    main()
