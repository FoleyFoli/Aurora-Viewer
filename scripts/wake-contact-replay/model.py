"""Controlled six-metre hard-chine hull; paired waterline hull bounds live in hull.csv."""

from pathlib import Path

import numpy as np
from boat import boat_shader as basic_shader

HERE = Path(__file__).resolve().parent
STATIONS = np.loadtxt(HERE / "hull.csv", delimiter=",")


def boat_shader():
    src = basic_shader()
    src = src.replace(
        "let off=r*local.xy;",
        """let heel=frame.boat.w;
 let tilted=vec3<f32>(local.x,cos(heel)*local.y-sin(heel)*local.z,sin(heel)*local.y+cos(heel)*local.z);
 let norm=vec3<f32>(normal.x,cos(heel)*normal.y-sin(heel)*normal.z,sin(heel)*normal.y+cos(heel)*normal.z);
 let off=r*tilted.xy;""",
    )
    src = src.replace("frame.boat.w+local.z", "20.0+tilted.z").replace(
        "r*normal.xy,normal.z", "r*norm.xy,norm.z"
    )
    return src


def mesh():
    verts = []

    def tri(a, b, c, color):
        a, b, c = map(np.asarray, (a, b, c))
        n = np.cross(b - a, c - a)
        if np.linalg.norm(n) < 1e-7:
            return
        n /= np.linalg.norm(n)
        for p in (a, b, c):
            verts.append([*p, *n, *color])

    def quad(a, b, c, d, color):
        tri(a, b, c, color)
        tri(a, c, d, color)

    tops = []
    for x, beam, keel, deck in STATIONS:
        tops.append(
            np.array(
                [
                    (x, -beam * 0.94, deck),
                    (x, -beam, 0.09),
                    (x, -beam * 0.85, keel * 0.16),
                    (x, 0, keel),
                    (x, beam * 0.85, keel * 0.16),
                    (x, beam, 0.09),
                    (x, beam * 0.94, deck),
                ]
            )
        )
    ivory = (0.84, 0.75, 0.60)
    navy = (0.035, 0.068, 0.095)
    trim = (0.38, 0.20, 0.105)
    for i, (a, b) in enumerate(zip(tops, tops[1:])):
        for k in range(6):
            quad(a[k], b[k], b[k + 1], a[k + 1], ivory if k in (0, 5) else navy)
        for k in (0, 6):
            shift = np.array([0, -np.sign(a[k][1]) * 0.14, 0])
            quad(a[k], a[k] + shift, b[k] + shift, b[k], trim)
        if i >= 5:
            quad(a[0], b[0], b[6], a[6], ivory)
    for end in (tops[0], tops[-1]):
        for i in range(1, len(end) - 1):
            tri(end[0], end[i], end[i + 1], ivory)

    def box(x, y, z, sx, sy, sz, color):
        a, b = x - sx / 2, x + sx / 2
        c, d = y - sy / 2, y + sy / 2
        e = z - sz / 2
        f = z + sz / 2
        pts = [(a, c), (b, c), (b, d), (a, d)]
        quad(*(tuple(pt) + (f,) for pt in pts), color)
        for left, right in zip(pts, pts[1:] + pts[:1]):
            quad((*left, e), (*right, e), (*right, f), (*left, f), color)

    box(-0.69, 0, 0.12, 3.80, 1.52, 0.14, (0.26, 0.13, 0.067))
    for x, w in [(-2.08, 1.52), (-0.05, 0.58)]:
        for y in [0] if x < -1 else [-0.46, 0.46]:
            box(x, y, 0.34, 0.50, w, 0.26, (0.56, 0.29, 0.13))
            box(x - 0.22, y, 0.52, 0.13, w, 0.40, (0.62, 0.35, 0.16))
    glass = (0.082, 0.15, 0.19)
    quad(
        (1.20, -0.78, 0.56),
        (1.20, 0.78, 0.56),
        (0.89, 0.68, 0.95),
        (0.89, -0.68, 0.95),
        glass,
    )
    for sign in (-1, 1):
        tri(
            (1.20, sign * 0.78, 0.56),
            (0.42, sign * 0.84, 0.55),
            (0.89, sign * 0.68, 0.95),
            glass,
        )
    return np.asarray(verts, np.float32)
