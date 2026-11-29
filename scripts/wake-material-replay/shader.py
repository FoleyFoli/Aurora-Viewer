from pathlib import Path
import re
import os

SCRIPTS = Path(__file__).resolve().parent
Q = Path(os.environ["WATER_REPLAY_WORK"])


def between(s, a, b):
    return s[s.index(a) : s.index(b, s.index(a))]


def fn(s, name):
    start = re.search(r"\bfn\s+" + name + r"\s*\(", s).start()
    depth = 0
    for i in range(s.index("{", start), len(s)):
        depth += (s[i] == "{") - (s[i] == "}")
        if depth == 0:
            return s[start : i + 1]


def construct(src):
    env = (src / "env.wgsl").read_text()
    common = (src / "common.wgsl").read_text()
    dist = (src / "ocean_distant.wgsl").read_text()
    funcs = between(common, "fn ocean_rotate(", "fn ocean_shoreward_wave(")
    funcs += between(dist, "struct OceanWind", "fn ocean_spectral_surface(")
    funcs += fn(common, "ocean_film_footprint")
    funcs += between(
        common,
        (
            "fn vessel_covered_area("
            if "fn vessel_covered_area" in common
            else "fn vessel_film_layer("
        ),
        "// Bicubic B-spline",
    )
    funcs += "\n".join(
        fn(common, f)
        for f in ("water_fx_uv", "water_atlas_uv", "water_atlas_row", "vessel_sample")
    )
    funcs += "\n".join(
        fn(env, f)
        for f in (
            "ocean_optical_footprint",
            "ocean_swell_sky_ray",
            "water_unit",
            "ocean_plume_light",
            "ocean_film_light",
            "ocean_material_variance",
            "ocean_sky_cone_ray",
            "ocean_reflection_variance",
            "ocean_filtered_fresnel",
            "ocean_sun_response",
        )
    )
    if "fn vessel_ripple_jacobian" in env:
        funcs += fn(env, "vessel_ripple_jacobian")
    normal = between(env, "let furrow=", "// Only actual EEP").split(";", 1)[1] + "}"
    if "let exposed_break=" in normal:
        # This fixture is an infinite deep sea. It has no depth capture or
        # shore receiver; keep the production ripple and wake calculations.
        coast = between(normal, "let geometric=cross(water_dx,water_dy);", "var wind:OceanWind;")
        normal = normal.replace(coast, "let shore_film=0.0; let exposed_break=0.0;\n    ")
    material = between(
        env, "var breaker=ocean_crest_material", "// Legacy hazeF"
    ).split(";", 1)[1]
    material = material[: material.index("    // Water's legacy atmosphere")]
    film = between(
        env, "if(spectral_foam>traditional_foam)", "    // waterF.glsl: frag_color"
    ).strip()[:-1]
    rough = ""
    if "fn vessel_film_light" in env:
        funcs += fn(env, "vessel_film_light")
    if "vessel_variance" in env:
        rough = "material_variance+=vessel_variance;"
        assert "ocean_material_variance(frame.water_params.w)+vessel_variance" in env
    result = (
        (SCRIPTS / "fixture.wgsl")
        .read_text()
        .replace("SOURCE_FUNCS", funcs)
        .replace("NORMAL_CODE", normal)
        .replace("MATERIAL_CODE", material)
        .replace("ROUGHNESS_CODE", rough)
        .replace("FILM_LIGHT", film)
    )
    if "let ambient_film" in env:
        result = result.replace(
            "let spectral_foam=breaker.x;", "let spectral_foam=ambient_film;"
        ).replace("if(spectral_foam>0.0){", "if(max(spectral_foam,vessel_film)>0.0){")
    return result
