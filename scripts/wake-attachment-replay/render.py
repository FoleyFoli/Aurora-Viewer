"""Render and measure one kit in a fresh process using its own shader sources."""

import json
import os
import sys
from pathlib import Path

import numpy as np
from PIL import Image

HERE = Path(__file__).resolve().parent
SOURCE = Path(os.environ["WATER_REPLAY_SOURCE"])
WORK = Path(os.environ["WATER_REPLAY_WORK"])
sys.path.insert(0, str(SOURCE / "scripts/wake-contact-replay"))
from contact_fixture import NEW, Course, surface
from gpu import A, B, D, bind, buf, compute, cs, sm, unit
from model import mesh
from shader import between

REPLAY = Course(640, 360)
geometry = between(
    (NEW / "env.wgsl").read_text(),
    "// BEGIN HULL CONTACT GEOMETRY",
    "// END HULL CONTACT GEOMETRY",
)
declarations = (
    (SOURCE / "scripts/wake-contact-replay/contact_overlay.wgsl")
    .read_text()
    .split("CONTACT_GEOMETRY")[0]
)
pipeline = compute(
    sm(surface(NEW) + declarations + geometry + (HERE / "readback.wgsl").read_text()),
    "probe",
)
outbuf = buf(2 * 41 * 2 * 16, B.STORAGE | B.COPY_SRC)
bindings = {
    i: v for i, v in REPLAY.surface_resources[1].items() if i in (0, 1, 2, 7, 8)
}
group = bind(pipeline, bindings | {9: REPLAY.live, 10: outbuf})
triangles = mesh()[:, :3].astype(float).reshape(-1, 3, 3)


def signed_errors(pts, tangent, boat, heading, roll, forward, side):
    # Independently intersect the displayed triangles at the *GPU* root height
    # and its exact longitudinal station. The tests in the Rust sampler query
    # the lower-frequency CPU water approximation and run less often.
    cr, sr = np.cos(roll), np.sin(roll)
    ch, sh = np.cos(heading), np.sin(heading)
    roll_z = np.array([[1, 0, 0], [0, cr, -sr], [0, sr, cr]])
    yaw_z = np.array([[ch, -sh, 0], [sh, ch, 0], [0, 0, 1]])
    hull = triangles @ (yaw_z @ roll_z).T
    hull[:, :, 2] += 20 + tangent[0] + hull[:, :, :2] @ tangent[1:3]
    hull[:, :, :2] += boat
    along = hull[:, :, :2] @ forward
    out = np.array([-forward[1], forward[0]]) * side
    transverse = hull[:, :, :2] @ out
    height = hull[:, :, 2]
    da, db = along[:, 1] - along[:, 0], along[:, 2] - along[:, 0]
    za, zb = height[:, 1] - height[:, 0], height[:, 2] - height[:, 0]
    det = da * zb - db * za
    valid = abs(det) > 1e-11
    den = np.where(valid, det, 1)
    errors = []
    for p in pts:
        x, z = p[:2] @ forward - along[:, 0], p[2] - height[:, 0]
        u, v = (x * zb - db * z) / den, (da * z - za * x) / den
        inside = valid & (u >= -1e-7) & (v >= -1e-7) & (u + v <= 1 + 1e-7)
        radii = (
            transverse[:, 0]
            + u * (transverse[:, 1] - transverse[:, 0])
            + v * (transverse[:, 2] - transverse[:, 0])
        )
        # If the rendered wave has entirely cleared the fixture flank, report
        # an unmatched probe; do not score a hit on the far side of the boat.
        near_side = inside & (radii > boat @ out)
        errors.append(
            float(p[:2] @ out - radii[near_side].max()) if np.any(near_side) else None
        )
    return errors


def measure(mph, i):
    events = REPLAY.hist[mph][i]
    contacts = events[events[:, 9] == 10]
    if len(contacts) == 0:
        return []
    assert len(contacts) <= 2
    # draw() uses the same buffer but contains both sheets and droplets. Give
    # the diagnostic only kind-10 rows after that frame's draws are complete.
    D.queue.write_buffer(REPLAY.live, 0, contacts)
    command = D.create_command_encoder()
    cs(command, pipeline, group, (len(contacts) * 41, 1, 1))
    D.queue.submit([command.finish()])
    data = np.frombuffer(D.queue.read_buffer(outbuf), np.float32).reshape(2, 41, 2, 4)
    _, x, y, heading, *_ = REPLAY.poses[mph][i]
    rows = []
    for idx, event in enumerate(contacts):
        forward = event[4:6].astype(float)
        forward /= np.linalg.norm(forward)
        side = float(event[6])
        body = np.array([x, y], dtype=float)
        points = data[idx, :, 0, :3]
        assert np.all(np.isfinite(points))
        errors = signed_errors(
            points, data[idx, 0, 1], body, heading, REPLAY.heels[mph][i], forward, side
        )
        rows.append(
            {
                "side": int(side),
                "word": int(event[2]),
                "errors_m": errors,
                "life": data[idx, :, 1, 3].tolist(),
            }
        )
    return rows


def mirror_camera():
    # Observe the opposite flank at the same range, lens and height.
    f = REPLAY.frame_data.copy().reshape(-1, 4)
    direction = np.array([np.cos(f[9, 2]), np.sin(f[9, 2])])
    xy = f[9, :2]
    side = np.array([-direction[1], direction[0]])
    eye = np.r_[xy - 0.9 * direction - 8.5 * side, 21.70]
    target = np.r_[xy + 0.30 * direction, 20.02]
    look = unit(target - eye)
    right = unit(np.cross(look, [0, 0, 1]))
    up = unit(np.cross(right, look))
    f[0, :3], f[1, :3], f[2, :3], f[3, :3] = eye, right, up, look
    D.queue.write_buffer(REPLAY.fb, 0, f.reshape(-1))


def main():
    controls = "--controls" in sys.argv
    frames = [85] if controls else range(62, 109)
    results = []
    images = WORK / "images"
    images.mkdir(exist_ok=True)
    for mph, idx in [(21, i) for i in frames] + [(7, 130), (21, 230)]:
        REPLAY.frame(mph, idx, "side", low=True)
        frame = Image.fromarray(REPLAY.beauty(1, "full"))
        frame.save(images / f"{mph}-{idx:03d}.png")
        if mph == 21:
            mirror_camera()
            Image.fromarray(REPLAY.beauty(1, "full")).save(
                images / f"reverse-{mph}-{idx:03d}.png"
            )
        contacts = measure(mph, idx)
        results.append(
            {
                "mph": mph,
                "frame": idx,
                "heel": float(np.rad2deg(REPLAY.heels[mph][idx])),
                "contacts": contacts,
            }
        )
    (WORK / "probe.json").write_text(
        json.dumps({"adapter": dict(A.info), "samples": results})
    )


if __name__ == "__main__":
    main()
