from pathlib import Path
import numpy as np, wgpu, os, struct
from shader import Q, construct

SOURCE = Path(os.environ["WATER_REPLAY_SOURCE"])
SHADERS = Path("crates/aurora-render/src/shaders")
OLD = Path(os.environ["WATER_REPLAY_BASE"])
NEW = Path(os.environ.get("WATER_REPLAY_OPTICS", SOURCE / SHADERS))
for unchanged in ("ocean.wgsl", "ocean_spectral_build.wgsl"):
    if (NEW / unchanged).read_bytes() != (OLD / unchanged).read_bytes():
        raise ValueError(
            f"The shared-input replay requires identical {unchanged} in both versions"
        )

A = wgpu.gpu.request_adapter_sync()
D = A.request_device_sync()
B = wgpu.BufferUsage
T = wgpu.TextureUsage
f32 = lambda a: np.ascontiguousarray(a, np.float32)


def buf(size, usage):
    return D.create_buffer(size=size, usage=usage)


def data(a, usage):
    return D.create_buffer_with_data(data=a, usage=usage)


def tex(size, fmt, usage, **opt):
    return D.create_texture(size=size, format=fmt, usage=usage, **opt)


def sm(code):
    return D.create_shader_module(code=code)


def bind(p, resources):
    entries = [
        {
            "binding": i,
            "resource": {"buffer": v} if isinstance(v, wgpu.GPUBuffer) else v,
        }
        for i, v in resources.items()
    ]
    return D.create_bind_group(layout=p.get_bind_group_layout(0), entries=entries)


def compute(mod, name):
    return D.create_compute_pipeline(
        layout="auto", compute={"module": mod, "entry_point": name}
    )


def render(mod, vs, fs, targets, attrs=[], depth=False):
    vertex = {"module": mod, "entry_point": vs}
    if attrs:
        vertex["buffers"] = [
            {
                "array_stride": sum(x[1] for x in attrs),
                "attributes": [
                    {
                        "format": a[0],
                        "shader_location": i,
                        "offset": sum(b[1] for b in attrs[:i]),
                    }
                    for i, a in enumerate(attrs)
                ],
            }
        ]
    opt = (
        {
            "depth_stencil": {
                "format": "depth24plus",
                "depth_compare": "less-equal",
                "depth_write_enabled": True,
            }
        }
        if depth
        else {}
    )
    return D.create_render_pipeline(
        layout="auto",
        vertex=vertex,
        primitive={"topology": "triangle-list"},
        fragment={"module": mod, "entry_point": fs, "targets": targets},
        **opt,
    )


def cs(enc, p, grp, xyz):
    pas = enc.begin_compute_pass()
    pas.set_pipeline(p)
    pas.set_bind_group(0, grp)
    pas.dispatch_workgroups(*xyz)
    pas.end()


def write_tex(t, mip, layer, w, h, raw, row):
    D.queue.write_texture(
        {"texture": t, "mip_level": mip, "origin": (0, 0, layer)},
        raw,
        {"bytes_per_row": row, "rows_per_image": h},
        (w, h, 1),
    )


def unit(p):
    return p / np.linalg.norm(p)


class Replay:
    def __init__(self, w, h, wake_sources=None, surface_sources=None,
                 surface_builder=construct, boat_model=None):
        self.w = w
        self.h = h
        self.out = tex((w, h, 1), "rgba8unorm-srgb", T.RENDER_ATTACHMENT | T.COPY_SRC)
        self.depth = tex((w, h, 1), "depth24plus", T.RENDER_ATTACHMENT)
        self.fb = buf(11 * 16, B.UNIFORM | B.COPY_DST)
        self.water = buf(7 * 16, B.UNIFORM | B.COPY_DST)
        self.fx = buf(64, B.UNIFORM | B.COPY_DST)
        self.events = buf(1024 * 48, B.STORAGE | B.COPY_DST)
        self.fft_params = buf(80, B.UNIFORM | B.COPY_DST)
        modes = data((Q / "spectrum.bin").read_bytes(), B.STORAGE)
        self.field = buf(7 * 128 * 128 * 16, B.STORAGE)
        tmp = buf(self.field.size, B.STORAGE)
        m = sm((NEW / "ocean.wgsl").read_text())
        self.fft = []
        for i, (name, src, dst) in enumerate(
            [
                ("evolve", modes, self.field),
                ("rows", self.field, tmp),
                ("columns", tmp, self.field),
            ]
        ):
            p = compute(m, name)
            self.fft.append(
                (
                    p,
                    bind(
                        p, {**({0: self.fft_params} if i == 0 else {}), 1: src, 2: dst}
                    ),
                    (16, 16, 3) if i == 0 else (128, 7, 1),
                )
            )
        spectrum = tex(
            (128, 128, 5),
            "rgba16float",
            T.TEXTURE_BINDING | T.STORAGE_BINDING,
            mip_level_count=8,
        )
        m = sm((NEW / "ocean_spectral_build.wgsl").read_text())
        base, mip = [compute(m, n) for n in ["base", "mip"]]
        views = [
            spectrum.create_view(
                dimension="2d-array", base_mip_level=i, mip_level_count=1
            )
            for i in range(8)
        ]
        self.fft.append(
            (
                base,
                bind(base, {0: self.field, 1: self.fft_params, 2: views[0]}),
                (16, 16, 1),
            )
        )
        for i in range(1, 8):
            n = max(16 >> i, 1)
            self.fft.append((mip, bind(mip, {2: views[i], 3: views[i - 1]}), (n, n, 5)))
        self.size = 256
        self.ext = 160.0
        bed = tex((64, 64, 1), "rg32float", T.TEXTURE_BINDING | T.COPY_DST)
        g = np.zeros((64, 64, 2), np.float32)
        g[:, :, 1] = 20.0
        write_tex(bed, 0, 0, 64, 64, g, 64 * 8)
        # The v31/v32 material comparison shares its archived wake shader.
        # Shape comparisons supply separate shaders, targets and bind groups.
        wake_sources = wake_sources or (OLD / "water_wake.wgsl",) * 2
        self.wake_fields = {}
        for path in dict.fromkeys(wake_sources):
            atlas = tex(
                (self.size, self.size * 3, 1),
                "rgba16float",
                T.RENDER_ATTACHMENT | T.TEXTURE_BINDING | T.COPY_SRC,
            )
            plus = {"operation": "add", "src_factor": "one", "dst_factor": "one"}
            wake = render(
                sm(path.read_text()),
                "vs_wake",
                "fs_wake",
                [{"format": "rgba16float", "blend": {"color": plus, "alpha": plus}}],
            )
            group = bind(wake, {0: self.fx, 1: self.events, 2: bed.create_view()})
            self.wake_fields[path] = (atlas, wake, group)
        self.atlases = [self.wake_fields[path][0] for path in wake_sources]
        repeat = dict(
            address_mode_u="repeat",
            address_mode_v="repeat",
            mag_filter="linear",
            min_filter="linear",
            mipmap_filter="linear",
        )
        sampler = D.create_sampler(**repeat)
        film_sampler = D.create_sampler(**repeat, max_anisotropy=8)
        clamp = D.create_sampler(mag_filter="linear", min_filter="linear")
        # A historical --source may predate shoreline foam or the additional motifs.
        foam_dir = SOURCE / "assets/ocean-foam"
        foam_layers = ["crest-film", "vessel-film"]
        if (foam_dir / "shore-wash.rgba8").is_file():
            foam_layers.append("shore-wash")
        if (foam_dir / "shore-wash-1.rgba8").is_file():
            foam_layers.extend(("shore-wash-1", "shore-wash-2", "shore-wash-3"))
        if (foam_dir / "shore-film.rgba8").is_file():
            foam_layers.append("shore-film")
        patt = tex(
            (512, 512, len(foam_layers)),
            "rgba8unorm",
            T.COPY_DST | T.TEXTURE_BINDING,
            mip_level_count=10,
        )
        for k, name in enumerate(foam_layers):
            packed = (foam_dir / f"{name}.rgba8").read_bytes()
            offset = 0
            for mip in range(10):
                n = 512 >> mip
                size = 4 * n * n
                write_tex(patt, mip, k, n, n, packed[offset : offset + size], 4 * n)
                offset += size
            assert offset == len(packed)
        self.surface = []
        self.surface_resources = []
        for index, source in enumerate(surface_sources or (OLD, NEW)):
            code = surface_builder(source)
            (
                Q / ("captured_" + ("before" if index == 0 else "after") + ".wgsl")
            ).write_text(code)
            p = render(
                sm(code),
                "vs",
                "fs",
                [{"format": "rgba8unorm-srgb"}],
                [("float32x2", 8)],
                True,
            )
            resources = {
                0: self.fb, 1: self.water, 2: self.field,
                3: spectrum.create_view(dimension="2d-array"), 4: sampler,
                5: patt.create_view(dimension="2d-array"), 6: film_sampler,
                7: self.atlases[index].create_view(), 8: clamp,
            }
            self.surface_resources.append(resources)
            self.surface.append((p, bind(p, resources)))
        xx, yy = np.meshgrid(np.linspace(-1.9, 1.9, 191), np.linspace(-3.8, 1.4, 211))
        self.mesh = data(f32(np.dstack([xx, yy])), B.VERTEX)
        ids = np.arange(xx.size, dtype=np.uint32).reshape(xx.shape)
        a = ids[:-1, :-1]
        b = ids[:-1, 1:]
        c = ids[1:, :-1]
        e = ids[1:, 1:]
        ii = np.dstack([a, b, c, c, b, e])
        self.idx = data(ii, B.INDEX)
        self.count = ii.size
        from boat import boat_mesh, boat_shader

        if boat_model is not None:
            boat_mesh, boat_shader = boat_model

        bp = render(
            sm(boat_shader()),
            "vs_boat",
            "fs_boat",
            [{"format": "rgba8unorm-srgb"}],
            [("float32x3", 12), ("float32x3", 12), ("float32x3", 12)],
            True,
        )
        verts = boat_mesh()
        self.boat = (
            bp,
            bind(bp, {0: self.fb, 1: self.water, 2: self.field}),
            data(verts, B.VERTEX),
            len(verts),
        )
        self.poses = {}
        self.hist = {}
        for mph in [7, 21]:
            self.poses[mph] = np.fromfile(Q / f"poses-{mph}.bin", np.float32).reshape(
                -1, 6
            )
            es = np.fromfile(Q / f"events-{mph}.bin", np.float32).reshape(-1, 12)
            cuts = np.cumsum(self.poses[mph][:, -1].astype(int))
            self.hist[mph] = np.split(es, cuts)[:-1]

    def set_frame(
        self,
        mph,
        f,
        low=False,
        without=False,
        debug=False,
        grazing=False,
        hull_only=False,
        trail=False,
        extra_flags=0,
    ):
        t, x, y, heading, speed, n = self.poses[mph][f]
        events = self.hist[mph][f]
        flags = 1 | 2048 | extra_flags
        if not without:
            flags |= 65536
            if not hull_only:
                flags |= 131072
        family = f32([1, 0, 1, 0, t, 2.0, 0, 0.5, 1, 0, 1, 0, t, 1.0, 0, 0.5])
        fft = f32([*family, 1.0, 1.0, 0, 0])
        D.queue.write_buffer(self.fft_params, 0, fft)
        c = np.array([x, y])
        d = np.array([np.cos(heading), np.sin(heading)])
        r = np.array([d[1], -d[0]])
        if trail:
            eye = np.r_[c - 32.0 * d + r, 24.8 if grazing else 32.0]
            target = np.r_[c - 11.5 * d, 19.0]
        elif grazing:
            eye = np.r_[c - 19 * d + 0.7 * r, 22.5]
            target = np.r_[c - 4.9 * d, 19.5]
        else:
            eye = np.r_[c - 13.0 * d + 2.55 * r, 25.9]
            target = np.r_[c - 4.4 * d, 20.75]
        forward = unit(target - eye)
        right = unit(np.cross(forward, [0, 0, 1.0]))
        up = unit(np.cross(right, forward))
        self.eye = eye
        self.aim = target
        self.ffs = (right, up, forward)
        # Fixed source in world space. Low sun lies ahead on the straight, glancing across the shoulders during the turn.
        angle = np.radians(5 if low else 51)
        az = np.radians(91.0 if low else 48.0)
        light = [np.cos(angle) * np.cos(az), np.cos(angle) * np.sin(az), np.sin(angle)]
        if low:
            hz = (0.76, 0.51, 0.57)
            ze = (0.235, 0.255, 0.42)
            sun = (1.9, 0.82, 0.46)
            fog = (0.030, 0.040, 0.056)
        else:
            hz = (0.59, 0.74, 0.87)
            ze = (0.25, 0.48, 0.73)
            sun = (1.16, 1.02, 0.84)
            fog = (0.022, 0.068, 0.094)
        vfov = np.radians(17.0 if grazing else 31.0)
        tan = np.tan(vfov / 2)
        fr = f32(
            [
                *eye,
                t,
                *right,
                tan * self.w / self.h,
                *up,
                tan,
                *forward,
                0,
                *hz,
                0,
                *ze,
                0,
                *sun,
                0,
                *light,
                1,
                *fog,
                1,
                x,
                y,
                heading,
                20,
                low,
                self.w,
                debug,
                self.h,
            ]
        )
        self.frame_data = fr
        D.queue.write_buffer(self.fb, 0, fr)
        origin = np.floor(eye[:2] / (self.ext / 32)) * (self.ext / 32) - self.ext / 2
        self.origin = origin
        area = f32([*origin, self.ext, self.size / self.ext])
        counts = np.array([len(events), 0, flags, getattr(self, "quality", 0)], np.uint32)
        D.queue.write_buffer(
            self.fx,
            0,
            area.tobytes() + bytes(16) + f32([t, 0, 0, 0]).tobytes() + counts.tobytes(),
        )
        D.queue.write_buffer(
            self.water,
            0,
            area.tobytes()
            + f32([0, 0, 1, 1]).tobytes()
            + family.tobytes()
            + counts.tobytes(),
        )
        if len(events):
            D.queue.write_buffer(self.events, 0, events)
        enc = D.create_command_encoder()
        for p, g, xyz in self.fft:
            cs(enc, p, g, xyz)
        for path, (atlas, wake, group) in self.wake_fields.items():
            a = enc.begin_render_pass(
                color_attachments=[
                    {
                        "view": atlas.create_view(),
                        "load_op": "clear",
                        "store_op": "store",
                        "clear_value": (0, 0, 0, 0),
                    }
                ]
            )
            a.set_viewport(0, self.size * 2, self.size, self.size, 0, 1)
            a.set_pipeline(wake)
            a.set_bind_group(0, group)
            count = self.wake_count(path, events)
            if count:
                a.draw(6, count)
            a.end()
        D.queue.submit([enc.finish()])

    def wake_count(self, path, events):
        return len(events)

    def draw(self, ver, boat=True, overlay=None):
        p, g = self.surface[ver]
        enc = D.create_command_encoder()
        a = enc.begin_render_pass(
            color_attachments=[
                {
                    "view": self.out.create_view(),
                    "load_op": "clear",
                    "store_op": "store",
                    "clear_value": (0.22, 0.31, 0.41, 1),
                }
            ],
            depth_stencil_attachment={
                "view": self.depth.create_view(),
                "depth_load_op": "clear",
                "depth_store_op": "store",
                "depth_clear_value": 1,
            },
        )
        if getattr(self, "background", None) is not None:
            sky, sky_group = self.background
            a.set_pipeline(sky)
            a.set_bind_group(0, sky_group)
            a.draw(3)
        a.set_pipeline(p)
        a.set_bind_group(0, g)
        a.set_vertex_buffer(0, self.mesh)
        a.set_index_buffer(self.idx, "uint32")
        a.draw_indexed(self.count)
        if boat:
            bp, bg, verts, n = self.boat
            a.set_pipeline(bp)
            a.set_bind_group(0, bg)
            a.set_vertex_buffer(0, verts)
            a.draw(n)
        if overlay is not None:
            overlay(a)
        a.end()
        D.queue.submit([enc.finish()])
        raw = D.queue.read_texture(
            {"texture": self.out},
            {"bytes_per_row": self.w * 4, "rows_per_image": self.h},
            (self.w, self.h, 1),
        )
        return np.array(
            np.frombuffer(raw, np.uint8).reshape(self.h, self.w, 4)[:, :, :3]
        )
