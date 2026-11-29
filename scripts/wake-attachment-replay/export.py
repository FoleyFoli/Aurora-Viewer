"""Run each kit's native hull collector on the v34 comparison course."""

import os
import runpy
import subprocess
import sys
from pathlib import Path


def run(source: Path, dest: Path, fitted: bool):
    dest.mkdir(parents=True, exist_ok=True)
    base = source / "scripts/wake-contact-replay"
    course = base / "course.rs"
    env = os.environ | {"WATER_REPLAY_STATIONS": str(base / "hull.csv")}
    if fitted:
        shared = source / "scripts/wake-material-replay"
        sys.path.insert(0, str(shared))
        try:
            vertices = runpy.run_path(str(base / "model.py"))["mesh"]()[:, :3]
        finally:
            sys.path.pop(0)
        mesh_file = dest / "displayed-hull.f32"
        vertices.astype("<f4").tofile(mesh_file)
        env["FIXTURE_TRIANGLES"] = str(mesh_file)
        # Use the viewer's two-sided triangle intersection. The replay has one
        # small resident fixture mesh and can brute-force its faces.
        pick = (source / "crates/aurora-viewer/src/media/pick.rs").read_text()
        triangle_test = pick[
            pick.index("pub struct TriangleHit") : pick.index(
                "/// Nearest intersection"
            )
        ]
        original = course.read_text()
        replace = "boats.update_breakers(t,p.center,80.0,|xy,level|"
        if original.count(replace) != 1:
            raise ValueError("The reference course surface callback changed")
        updated = original.replace(
            replace, "boats.update_breakers_with_mesh(t,p.center,80.0,|xy,level|"
        )
        end = "         });\n         // END CANDIDATE"
        if updated.count(end) != 1:
            raise ValueError("The reference course surface callback end changed")
        updated = updated.replace(
            end,
            """         }, |_, station, out, z, beam| {
             let start = 1.35 * beam + 0.11;
             let origin = rot.conjugate() * ((station + out * start).extend(z) - root);
             let inward = rot.conjugate() * (-out).extend(0.0);
             triangles.iter().filter_map(|tri| ray_triangle(origin, inward, tri[0], tri[1], tri[2], true))
                 .map(|hit| hit.t).filter(|&t| t >= 0.0 && t < start).min_by(f32::total_cmp)
                 .map(|t| hulls::SectionHit::Width(start - t)).unwrap_or(hulls::SectionHit::Dry)
         });
         // END CANDIDATE""",
        )
        load = """let bytes = std::fs::read(std::env::var("FIXTURE_TRIANGLES").unwrap()).unwrap();
 let verts: Vec<Vec3> = bytes.chunks_exact(12).map(|p| Vec3::from_array(
     std::array::from_fn(|i| f32::from_le_bytes(p[i*4..i*4+4].try_into().unwrap())))).collect();
 let triangles = verts.as_chunks::<3>().0;
 """
        path = dest / "mesh-course.rs"
        path.write_text(triangle_test + "\n" + load + updated)
        course = path
    env["WATER_REPLAY_COURSE"] = str(course)
    env.setdefault("CARGO_TARGET_DIR", str(dest.parent / "rust-target"))
    subprocess.run(
        [
            sys.executable,
            str(source / "scripts/wake-material-replay/export-inputs.py"),
            str(source),
            str(dest),
        ],
        env=env,
        check=True,
    )
