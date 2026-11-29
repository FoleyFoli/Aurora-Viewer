from pathlib import Path
from functools import lru_cache
import re
import numpy as np
import wgpu


def comparison_inputs(baseline, candidate):
    """Read display labels from the two source kits; also support plain checkouts."""
    entries = []
    for role, source in (("before", baseline), ("after", candidate)):
        readme = source.parent / "README.txt"
        label = role
        if readme.is_file():
            with readme.open(encoding="utf-8-sig") as f:
                match = re.match(r"Aurora Water (v[0-9]+)\b", f.readline())
            if match:
                label = match.group(1)
        entries.append((label, source))
    if entries[0][0] == entries[1][0]:
        return [("before", baseline), ("after", candidate)]
    return entries


def wgsl_function(s, name):
    start = s.index("fn " + name + "(")
    return s[start : s.index("\n}", start) + 2]


def shader(src):
    sd = src / "crates/aurora-render/src/shaders"
    common = (sd / "common.wgsl").read_text()
    env = (sd / "env.wgsl").read_text()
    shore = (sd / "shoreward_wave.wgsl").read_text()
    art = common[
        common.index(wgsl_function(common, "shore_wash_foam_pattern"))
        + len(wgsl_function(common, "shore_wash_foam_pattern")) : common.index(
            "fn vessel_covered_area"
        )
    ]
    modern = "fn shore_art_phase(" in (art + shore)
    # Keep the actual production sample logic. Substitute only the known
    # camera/shore inputs that the viewer normally supplies in its draw pass.
    call = ",shore_art_phase(coast.phase,0.0)" if modern else ""
    spend = env[env.index("struct ShoreResidue") : env.index("fn shore_surface_wash")]
    land = wgsl_function(env, "shore_surface_sample")
    land = land[
        land.index("let wash=shore_runup") : land.index(
            "// The ocean has sole ownership"
        )
    ]
    land = land.replace("family.state.x", "params.view.w").replace(
        "family.state.w", "0.0"
    )
    land += "\n    return result;\n}\n"
    deposit = wgsl_function(env, "shore_deposit_coverage")
    water = env[
        env.index("let coast_gate=smoothstep(0.08,0.50,normal_length)") : env.index(
            "            if(water_fx_on(2u)){\n                // The local history"
        )
    ]
    # The staging inputs describe a known opaque planar bank at uniform grade.
    water = (
        water.rstrip()
        .rsplit("}", 1)[0]
        .replace("water_fx_on(2u)", "true")
        .replace("in.world_pos.xy", "p")
    )
    water = water.replace("state.x", "params.view.w")
    return (
        Path(__file__)
        .with_name("stage.wgsl")
        .read_text()
        .replace("/* OCEAN */", shore)
        .replace("/* HASH */", wgsl_function(common, "water_hash_u32"))
        .replace("/* ART */", art)
        .replace(
            "/* LAND */",
            spend
            + "\nfn ground_wash(coast:ShorewardWave,height_above:f32,slope:f32,land:f32)->ShoreResidue{\n"
            + land
            + "\n"
            + deposit,
        )
        .replace("/* WATER */", water)
        .replace("/* BEAT */", call)
    )


class Device:
    def __init__(self):
        self.adapter = wgpu.gpu.request_adapter_sync()
        self.gpu = self.adapter.request_device_sync()


class Material:
    def __init__(self, ctx, src, shelter=175):
        gpu = ctx.gpu
        self.gpu = gpu
        self.source = src
        self.layer_names = ["crest-film", "vessel-film", "shore-wash"]
        foam = src / "assets/ocean-foam"
        self.layer_names.extend(x.stem for x in sorted(foam.glob("shore-wash-*.rgba8")))
        if (foam / "shore-film.rgba8").is_file():
            self.layer_names.append("shore-film")
        self.atlas = gpu.create_texture(
            size=(512, 512, len(self.layer_names)),
            format="rgba8unorm",
            usage=6,
            mip_level_count=10,
        )
        for i, name in enumerate(self.layer_names):
            b = (foam / (name + ".rgba8")).read_bytes()
            pos = 0
            for m in range(10):
                n = 512 >> m
                nbytes = n * n * 4
                gpu.queue.write_texture(
                    {"texture": self.atlas, "mip_level": m, "origin": (0, 0, i)},
                    b[pos : pos + nbytes],
                    {"bytes_per_row": 4 * n, "rows_per_image": n},
                    (n, n, 1),
                )
                pos += nbytes
            assert pos == len(b)
        sampler = gpu.create_sampler(
            address_mode_u="repeat",
            address_mode_v="repeat",
            mag_filter="linear",
            min_filter="linear",
            mipmap_filter="linear",
            max_anisotropy=8,
        )
        self.bed = gpu.create_texture(size=(64, 129, 1), format="rgba32float", usage=6)
        bed = np.zeros((129, 64, 4), "f4")
        x = (np.arange(64) + 0.5) * 2 - 64
        bed[65:, :, 0] = -x * 0.125
        bed[65:, :, 2] = shelter
        bed[65:, :, 3] = (np.maximum(0.0, 64 - x) * 128).astype("u4") * 256 + 255
        gpu.queue.write_texture(
            {"texture": self.bed}, bed, {"bytes_per_row": 64 * 16}, (64, 129, 1)
        )
        self.uniform = gpu.create_buffer(
            size=64, usage=wgpu.BufferUsage.UNIFORM | wgpu.BufferUsage.COPY_DST
        )
        shader_code = shader(src)
        mod = gpu.create_shader_module(code=shader_code)
        self.pipe = gpu.create_render_pipeline(
            layout="auto",
            vertex={"module": mod, "entry_point": "vs"},
            primitive={"topology": "triangle-list"},
            fragment={
                "module": mod,
                "entry_point": "fs",
                "targets": [{"format": "rgba8unorm-srgb"}, {"format": "rgba16float"}],
            },
        )
        resources = [
            self.uniform,
            self.atlas.create_view(dimension="2d-array"),
            sampler,
            self.bed.create_view(),
        ]
        self.bg = gpu.create_bind_group(
            layout=self.pipe.get_bind_group_layout(0),
            entries=[
                {"binding": i, "resource": r if i else {"buffer": r}}
                for i, r in enumerate(resources)
            ],
        )

    @lru_cache(maxsize=5)
    def targets(self, w, h):
        return tuple(
            self.gpu.create_texture(
                size=(w, h, 1),
                format=f,
                usage=wgpu.TextureUsage.RENDER_ATTACHMENT | wgpu.TextureUsage.COPY_SRC,
            )
            for f in ("rgba8unorm-srgb", "rgba16float")
        )

    def render(
        self,
        w,
        h,
        t,
        mode=0,
        length=16.0,
        ylow=-8.0,
        cross_extent=0.68,
        origin=(0.0, 0.0),
        age=0.12,
        aspect=1.55,
        read="raw",
        theta=0.0,
        amp=1.0,
        camera_along=0.0,
    ):
        gpu = self.gpu
        u = np.array(
            [
                w,
                h,
                mode,
                t,
                length,
                ylow,
                cross_extent,
                age,
                *origin,
                theta,
                amp,
                aspect,
                camera_along,
                0,
                0,
            ],
            dtype="f4",
        )
        gpu.queue.write_buffer(self.uniform, 0, u)
        tg = self.targets(w, h)
        enc = gpu.create_command_encoder()
        pas = enc.begin_render_pass(
            color_attachments=[
                {
                    "view": tex.create_view(),
                    "load_op": "clear",
                    "store_op": "store",
                    "clear_value": (0, 0, 0, 0),
                }
                for tex in tg
            ]
        )
        pas.set_pipeline(self.pipe)
        pas.set_bind_group(0, self.bg)
        pas.draw(3)
        pas.end()
        gpu.queue.submit([enc.finish()])
        index = int(read == "raw")
        pixel_size = 8 if index else 4
        stride = (w * pixel_size + 255) // 256 * 256
        data = gpu.queue.read_texture(
            {"texture": tg[index]},
            {"bytes_per_row": stride, "rows_per_image": h},
            (w, h, 1),
        )
        dtype = "float16" if index else "uint8"
        return (
            np.frombuffer(data, "u1")
            .reshape(h, stride)[:, : w * pixel_size]
            .copy()
            .view(dtype)
            .reshape(h, w, 4)
        )
