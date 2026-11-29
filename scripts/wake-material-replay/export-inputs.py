"""Export the original viewer's FFT coefficients and 60 Hz course/emitter data for replay."""

from pathlib import Path
import os, sys, subprocess

src = Path(sys.argv[1]).resolve()
q = Path(sys.argv[2]).resolve()
crate = q / "exporter"
(crate / "src").mkdir(parents=True, exist_ok=True)
o = (src / "crates/aurora-render/src/ocean.rs").read_text()
h = Path(os.environ.get("WATER_REPLAY_HULLS", src / "crates/aurora-viewer/src/scene/water_hulls.rs")).read_text()
d = (src / "crates/aurora-viewer/src/demo_water_wake.rs").read_text()
o = o[o.index("pub const N:") : o.index("/// Conservative monotonic")]
h = (
    h[: h.index("#[cfg(test)]")]
    .replace("use aurora_render::WaterEvent;", "use super::WaterEvent;")
    .replace("use uuid::Uuid;", "type Uuid = u128;")
)
d = d[d.index("#[derive(Debug, Clone, Copy)]") : d.index("fn fixtures(")]
d = (
    d.replace("fn reference_pose(", "pub(super) fn reference_pose(")
    .replace("fn contact_heel(", "pub(super) fn contact_heel(")
    .replace("struct Pose {", "pub(super) struct Pose {")
    .replace("    center: Vec2,", "    pub(super) center: Vec2,")
    .replace("    heading: f32,", "    pub(super) heading: f32,")
    .replace("    speed: f32,", "    pub(super) speed: f32,")
)
consts = (
    (src / "crates/aurora-viewer/src/demo_water_wake.rs")
    .read_text()
    .split("const STRAIGHT:")[1]
    .split("pub(super) fn enabled")[0]
)
chart = "const STRAIGHT:" + consts + d
(crate / "Cargo.toml").write_text(
    '[package]\nname="wake-fixture-inputs"\nversion="0.1.0"\nedition="2024"\n[dependencies]\nglam="=0.33.12"\n'
)
t = """use glam::{Quat,Vec2,Vec3,IVec2};
use std::io::Write;
#[derive(Clone, Copy)] struct WaterEvent { position:[f32;4], motion:[f32;4], params:[f32;4] }
mod hulls {
HULLS
}
mod chart {
use glam::{Vec2,Vec3};
use std::f32::consts::{FRAC_PI_2,PI};
CHART
}
OCEAN
fn main() {
 let dir=std::env::args().nth(1).unwrap();
 let mut f=std::fs::File::create(format!("{dir}/spectrum.bin")).unwrap();
 for band in 0..3 { for mode in evolution_modes(band) {for v in mode {for x in v {f.write_all(&x.to_le_bytes()).unwrap();}}}}
 for mph in [7,21] {
 let mut poses=std::fs::File::create(format!("{dir}/poses-{mph}.bin")).unwrap();
 let mut out=std::fs::File::create(format!("{dir}/events-{mph}.bin")).unwrap(); let mut boats=hulls::Hulls::default();let mut history=Vec::new();
 for tick in 0..=1680 {let t=tick as f32/60.; let p=chart::reference_pose(t,mph as f32);
 let root=p.center.extend(20.-0.18);let rotation=Quat::from_rotation_z(p.heading);
 let mut hull=hulls::Hull::new(root,rotation,20.);hull.add_part(root,rotation,Vec3::new(3.,1.1,0.25),20.);
 boats.sample(1,hull,t,&mut history);boats.finish(t,&mut history);history.retain(|e|t-e.position[3]<7.);
 if tick%4==0{let snap=boats.snapshot(&history);for x in [t,p.center.x,p.center.y,p.heading,p.speed,snap.len() as f32] {poses.write_all(&x.to_le_bytes()).unwrap();}
 for e in snap {for v in [e.position,e.motion,e.params] {for x in v {out.write_all(&x.to_le_bytes()).unwrap();}}}}
 }}
}
"""
# Additional instrumented courses share the same FFT exporter and native sources.
custom = os.environ.get("WATER_REPLAY_COURSE")
if custom:
    t = t[:t.index(" for mph in [7,21]")] + Path(custom).read_text()

(crate / "src/main.rs").write_text(
    t.replace("HULLS", h).replace("OCEAN", o).replace("CHART", chart)
)
subprocess.run(
    [
        "cargo",
        "run",
        "--quiet",
        "--release",
        "--manifest-path",
        str(crate / "Cargo.toml"),
        "--",
        str(q),
    ],
    check=True,
)
