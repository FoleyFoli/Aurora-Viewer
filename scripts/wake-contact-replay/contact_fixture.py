"""Expose linear optical contributions and attach the production water-contact geometry."""

import sys
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
SHARED = HERE.parent / "wake-material-replay"
sys.path.insert(0, str(SHARED))
import model
from gpu import NEW, OLD, B, D, Q, Replay, T, bind, buf, render, sm, tex, unit
from shader import between, construct


def surface(src):
    s = construct(src)
    last = "return vec4<f32>(clamp(color,vec3<f32>(0.0),vec3<f32>(1.0)),1.0);"
    assert last in s
    # The controlled surface includes no other film source. Under v33's film
    # compositing each water contribution survives in this exact proportion.
    return s.replace(
        last,
        """
 if (frame.extra.z==4.0) {
    let d=in.world_pos.xy-frame.boat.xy;
    let axis=vec2<f32>(cos(frame.boat.z),sin(frame.boat.z));
    return vec4<f32>(dot(d,axis),dot(d,vec2<f32>(-axis.y,axis.x)),vessel_film,vessel_height);
 }
 if (frame.extra.z==5.0) {
    let Y=vec3<f32>(0.2126,0.7152,0.0722);
    let clear=1.0-0.98*vessel_film;
    let sky=dot(radiance*reflectance,Y)*clear;
    let sun=dot(glint,Y)*clear;
    let water=dot(body*(1.0-reflectance),Y)*clear;
    return vec4<f32>(sky,sun,water,dot(color,Y)-sky-sun-water);
 }
 """
        + last,
    )


class Course(Replay):
    def __init__(self, w, h, baseline_only=False):
        self.quality = 1
        new = OLD if baseline_only else NEW
        super().__init__(
            w,
            h,
            (OLD / "water_wake.wgsl", new / "water_wake.wgsl"),
            (OLD, new),
            surface_builder=surface,
            boat_model=(model.mesh, model.boat_shader),
        )
        self.diagnostic = tex(
            (w, h, 1), "rgba32float", T.RENDER_ATTACHMENT | T.COPY_SRC
        )
        self.diag_surfaces = []
        for i, src in enumerate((OLD, new)):
            p = render(
                sm(surface(src)),
                "vs",
                "fs",
                [{"format": "rgba32float"}],
                [("float32x2", 8)],
                True,
            )
            self.diag_surfaces.append((p, bind(p, self.surface_resources[i])))
        masksrc = model.boat_shader()
        start = masksrc.index(" let n=normalize(i.normal);")
        masksrc = masksrc[:start] + "return vec4<f32>(-999.0);}"
        mask = render(
            sm(masksrc),
            "vs_boat",
            "fs_boat",
            [{"format": "rgba32float"}],
            [("float32x3", 12)] * 3,
            True,
        )
        self.boat_mask = (mask, bind(mask, {0: self.fb, 1: self.water, 2: self.field}))

        sky = (
            surface(new)
            + """
struct SkyPoint {@builtin(position) clip:vec4<f32>, @location(0) ndc:vec2<f32>}
@vertex fn sky_vs(@builtin(vertex_index) id:u32)->SkyPoint{
 let coords=array<vec2<f32>,3>(vec2<f32>(-1.,-1.),vec2<f32>(3.,-1.),vec2<f32>(-1.,3.));
 return SkyPoint(vec4<f32>(coords[id],1.0,1.0),coords[id]);
}
@fragment fn sky_fs(in:SkyPoint)->@location(0) vec4<f32>{
 let ray=normalize(frame.forward.xyz+in.ndc.x*frame.right.w*frame.right.xyz+in.ndc.y*frame.up.w*frame.up.xyz);
 let disk=smoothstep(cos(0.021),cos(0.016),dot(ray,frame.sun_dir.xyz));
 return vec4<f32>(sky_color(ray)+disk*frame.sun_color.rgb,1.0);
}
"""
        )
        module = sm(sky)
        p = D.create_render_pipeline(
            layout="auto",
            vertex=dict(module=module, entry_point="sky_vs"),
            primitive=dict(topology="triangle-list"),
            fragment=dict(
                module=module,
                entry_point="sky_fs",
                targets=[dict(format="rgba8unorm-srgb")],
            ),
            depth_stencil=dict(
                format="depth24plus", depth_compare="always", depth_write_enabled=False
            ),
        )
        self.background = (p, bind(p, {0: self.fb}))
        self.overlays = []
        self.live = buf(128 * 48, B.STORAGE | B.COPY_DST)
        if not baseline_only:
            env = (new / "env.wgsl").read_text()
            geometry = between(
                env, "// BEGIN HULL CONTACT GEOMETRY", "// END HULL CONTACT GEOMETRY"
            )
            effect = (
                (HERE / "contact_overlay.wgsl")
                .read_text()
                .replace("CONTACT_GEOMETRY", geometry)
            )
            blend = dict(
                operation="add", src_factor="one", dst_factor="one-minus-src-alpha"
            )
            for droplets in (False, True):
                code = surface(new) + effect.replace("DROPLETS", str(droplets).lower())
                module = sm(code)
                pipeline = D.create_render_pipeline(
                    layout="auto",
                    vertex=dict(module=module, entry_point="vs_contact"),
                    primitive=dict(topology="triangle-list"),
                    fragment=dict(
                        module=module,
                        entry_point="fs_contact",
                        targets=[
                            dict(
                                format="rgba8unorm-srgb",
                                blend=dict(color=blend, alpha=blend),
                            )
                        ],
                    ),
                    depth_stencil=dict(
                        format="depth24plus",
                        depth_compare="less-equal",
                        depth_write_enabled=False,
                    ),
                )
                bindings = {
                    k: v
                    for k, v in self.surface_resources[1].items()
                    if k in (0, 1, 2, 7, 8)
                }
                self.overlays.append(
                    (pipeline, bind(pipeline, bindings | {9: self.live}))
                )

    def wake_count(self, path, events):
        if path.parent == OLD:
            n = int((events[:, 9] == 9).sum())
            assert np.all(
                events[:n, 9] == 9
            )  # archived collector emitted these rows, byte for byte
            return n
        return len(events)

    def beauty(self, version, mode="full"):
        if version == 0 or mode == "surface" or not self.live_count:
            return self.draw(version)

        def append(p):
            pipe, bg = self.overlays[1 if mode == "full" else 0]
            p.set_pipeline(pipe)
            p.set_bind_group(0, bg)
            p.draw(18, self.live_count * 6)

        return self.draw(version, overlay=append)

    def frame(self, mph, i, view, low=True, without=False, flags=0):
        super().set_frame(
            mph, i, low=low, grazing=view == "side", without=without, extra_flags=flags
        )
        events = self.hist[mph][i]
        age = self.poses[mph][i, 0] - events[:, 3]
        spray = (
            (events[:, 9] == 11) & (age >= 0.064) & (age < 0.57) & (events[:, 7] > 0.33)
        )
        live = events[(events[:, 9] == 10) | spray]
        self.live_count = len(live) if not without else 0
        if self.live_count:
            D.queue.write_buffer(self.live, 0, live)
        fr = self.frame_data.copy().reshape(-1, 4)
        _, x, y, h, _, _ = self.poses[mph][i]
        path = Q / f"heel-{mph}.bin"
        if not hasattr(self, "heels"):
            self.heels = {}
        if mph not in self.heels:
            self.heels[mph] = (
                np.fromfile(path, np.float32)
                if path.exists()
                else np.zeros(len(self.poses[mph]))
            )
        fr[9, 3] = self.heels[mph][i]
        c = np.array([x, y])
        d = np.array([np.cos(h), np.sin(h)])
        lateral = np.array([-d[1], d[0]])
        if view == "side":
            eye = np.r_[c - 0.9 * d + 8.5 * lateral, 21.70]
            target = np.r_[c + 0.30 * d, 20.02]
            degrees = 27
        else:
            eye = np.r_[c - 8.2 * d + 3.9 * lateral, 23.40]
            target = np.r_[c + 0.5 * d, 20.10]
            degrees = 32
        forward = unit(target - eye)
        right = unit(np.cross(forward, [0, 0, 1]))
        up = unit(np.cross(right, forward))
        tan = np.tan(np.radians(degrees / 2))
        fr[0, :3] = eye
        fr[1] = [*right, tan * self.w / self.h]
        fr[2] = [*up, tan]
        fr[3] = [*forward, 0]
        self.frame_data = fr.reshape(-1)
        D.queue.write_buffer(self.fb, 0, self.frame_data)

    def optical(self, version, mode):
        fr = self.frame_data.copy()
        fr[-2] = mode
        D.queue.write_buffer(self.fb, 0, fr)
        e = D.create_command_encoder()
        p = e.begin_render_pass(
            color_attachments=[
                dict(
                    view=self.diagnostic.create_view(),
                    clear_value=(-999.0,) * 4,
                    load_op="clear",
                    store_op="store",
                )
            ],
            depth_stencil_attachment=dict(
                view=self.depth.create_view(),
                depth_load_op="clear",
                depth_store_op="store",
                depth_clear_value=1.0,
            ),
        )
        pipe, group = self.diag_surfaces[version]
        p.set_pipeline(pipe)
        p.set_bind_group(0, group)
        p.set_vertex_buffer(0, self.mesh)
        p.set_index_buffer(self.idx, "uint32")
        p.draw_indexed(self.count)
        pipe, group = self.boat_mask
        p.set_pipeline(pipe)
        p.set_bind_group(0, group)
        p.set_vertex_buffer(0, self.boat[2])
        p.draw(self.boat[3])
        p.end()
        D.queue.submit([e.finish()])
        row = ((self.w * 16 + 255) // 256) * 256
        raw = D.queue.read_texture(
            {"texture": self.diagnostic},
            {"bytes_per_row": row, "rows_per_image": self.h},
            (self.w, self.h, 1),
        )
        D.queue.write_buffer(self.fb, 0, self.frame_data)
        return (
            np.frombuffer(raw, np.float32)
            .reshape(self.h, row // 4)[:, : self.w * 4]
            .reshape(self.h, self.w, 4)
            .copy()
        )
