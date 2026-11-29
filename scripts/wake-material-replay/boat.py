"""Simplified offline geometry at the native demo-boat dimensions and positions."""

from pathlib import Path
import numpy as np

Q = Path(__file__).resolve().parent


def boat_shader():
    text = (Q / "fixture.wgsl").read_text()
    frame = text[text.index("struct Frame") : text.index("@group(0) @binding(1)")]
    project = text[text.index("fn project") : text.index("@vertex fn vs")]
    from shader import between, fn
    import os

    src = (
        Path(os.environ["WATER_REPLAY_SOURCE"])
        / "crates/aurora-render/src/shaders/common.wgsl"
    )
    common = src.read_text()
    resources = (
        between(text, "struct Family", "struct Frame")
        + between(text, "@group(0) @binding(1)", "@group(0) @binding(3)")
        + fn(text, "water_fx_on")
    )
    return (
        frame
        + resources
        + between(common, "fn ocean_rotate(", "fn ocean_shoreward_wave(")
        + project
        + """
struct Surface{@builtin(position) pos:vec4<f32>,@location(0) normal:vec3<f32>,@location(1) rgb:vec3<f32>}
@vertex fn vs_boat(@location(0) local:vec3<f32>,@location(1) normal:vec3<f32>,@location(2) color:vec3<f32>)->Surface{
 let h=frame.boat.z;let r=mat2x2<f32>(vec2<f32>(cos(h),sin(h)),vec2<f32>(-sin(h),cos(h)));
 let off=r*local.xy;let estimate=ocean_band_sample(frame.boat.xy,0u);
 let b=ocean_band_sample(frame.boat.xy-estimate.d.xy,0u);
 let w=vec3<f32>(frame.boat.xy+off,frame.boat.w+local.z+3.0*(b.d.z+dot(off,vec2<f32>(b.dx.z,b.dy.z))));
 return Surface(project(w),vec3<f32>(r*normal.xy,normal.z),color);
}
@fragment fn fs_boat(i:Surface)->@location(0) vec4<f32>{
 let n=normalize(i.normal);let hemi=mix(frame.sky_horizon.rgb,frame.sky_zenith.rgb,0.5+0.5*n.z);
 return vec4<f32>(i.rgb*(hemi*0.71+frame.sun_color.rgb*max(0.0,dot(n,frame.sun_dir.xyz))*0.65),1.0);
}
"""
    )


def boat_mesh():
    verts = []

    def tri(a, b, c, col):
        a, b, c = map(np.asarray, [a, b, c])
        normal = np.cross(b - a, c - a)
        norm = np.linalg.norm(normal)
        if norm < 1e-12:
            return
        for p in (a, b, c):
            verts.append([*p, *(normal / norm), *col])

    def quad(a, b, c, d, col):
        tri(a, b, c, col)
        tri(a, c, d, col)

    def oval(x, y, z, sx, sy, sz, col, hollow=0):
        ring = np.array(
            [
                (np.cos(a) * sx * 0.5, np.sin(a) * sy * 0.5)
                for a in np.arange(48) * 2 * np.pi / 48
            ]
        )
        xy = np.array([x, y])
        bot, top = z - sz * 0.5, z + sz * 0.5
        for a, b in zip(ring, np.roll(ring, -1, axis=0)):
            A, B = xy + a, xy + b
            C, E = xy + hollow * a, xy + hollow * b
            quad((*A, bot), (*B, bot), (*B, top), (*A, top), col)
            if hollow:
                quad((*A, top), (*B, top), (*E, top), (*C, top), col)
                quad((*C, top), (*E, top), (*E, bot), (*C, bot), col)
            else:
                tri((x, y, top), (*A, top), (*B, top), col)

    def box(x, y, z, sx, sy, sz, col):
        x0, x1 = x - sx / 2, x + sx / 2
        y0, y1 = y - sy / 2, y + sy / 2
        z0, z1 = z - sz / 2, z + sz / 2
        a, b, c, d = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
        quad((*a, z1), (*b, z1), (*c, z1), (*d, z1), col)
        for l, r in zip([a, b, c, d], [b, c, d, a]):
            quad((*l, z0), (*r, z0), (*r, z1), (*l, z1), col)

    oval(0, 0, -0.18, 6, 2.2, 0.5, (0.41, 0.047, 0.026))
    oval(0, 0, 0.36, 6, 2.2, 0.6, (0.72, 0.61, 0.41), 0.85)
    oval(0, 0, 0.1, 5, 1.65, 0.12, (0.17, 0.091, 0.045))
    oval(1.65, 0, 0.65, 2.3, 1.8, 0.1, (0.72, 0.61, 0.41))
    box(-1.55, 0, 0.39, 0.65, 1.55, 0.32, (0.478, 0.13, 0.065))
    box(0.35, 0, 0.93, 0.08, 1.75, 0.52, (0.14, 0.21, 0.22))
    return np.asarray(verts, np.float32)
