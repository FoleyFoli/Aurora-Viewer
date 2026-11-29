//! Offline native and mesh beaches for waterline and foam comparisons.
use super::super::{prim, shape, te};
use crate::{scene::Scene, world::World};
use aurora_assets::import_mesh::{self, Face, Model, Vertex, encode};
use aurora_net::NetEvent;
use aurora_prim::{VolumeParams, extra::ExtraParams, params::*};
use glam::{Quat, Vec2, Vec3};
use std::sync::Arc;
use uuid::Uuid;

const BANK: Uuid = Uuid::from_u128(0x9950_2aa0_0000_0000_0000_0000_0022_0001);
const LEDGE: Uuid = Uuid::from_u128(0x9950_2aa0_0000_0000_0000_0000_0042_0001);
const LAP_LEDGE: Uuid = Uuid::from_u128(0x9950_2aa0_0000_0000_0000_0000_0043_0001);
const CLIFF_WALL: Uuid = Uuid::from_u128(0x9950_2aa0_0000_0000_0000_0044_0001);
pub(super) const LAP_CENTER: Vec2 = Vec2::new(128., 180.);
const LENGTH: f32 = 44.;
const WIDTH: f32 = 36.;
const X: f32 = 128.;
const Y: f32 = 180.;
const GRADE: f32 = 0.063;

pub(super) fn mirror_inland(mode: &str) -> Option<f32> {
    mode.split(':').find_map(|part| match part {
        "bank-land-east" => Some(1.),
        "bank-land-west" => Some(-1.),
        _ => None,
    })
}

pub(super) fn mirror_elevation(x: f32, level: f32, inland: f32) -> f32 {
    level + inland * (x - X) / 32.
}

pub(super) fn mirror_camera() -> (Vec3, Vec3) {
    // Keep compass east screen-right in both runs. Using the same waterline
    // coordinates also keeps the alongshore phase warp anchored in place.
    (Vec3::new(X, Y - 9., 24.5), Vec3::new(X, Y, 20.))
}

/// A shallow foreground bank leads to a steep headland to the north. Both
/// features use the native heightmap so the water pass sees real opaque depth.
pub(super) fn inlet_elevation(x: f32, y: f32, water: f32) -> f32 {
    let headland = (-((y - 220.) / 13.).powi(2)).exp();
    let shoreline_x = 109. + 3. * ((y - 179.) / 18.).sin() + 16. * headland;
    let grade = 0.16 + 1.25 * headland;
    water + ((shoreline_x - x) * grade).clamp(-15., 22.)
}

pub(super) fn inlet_camera() -> (Vec3, Vec3) {
    // Face away from the general demo's elevated primitive display.
    (Vec3::new(111., 174., 22.6), Vec3::new(124., 207., 19.9))
}

pub(super) fn install_mirror_stakes(world: &mut World) {
    let Some(handle) = world.main_region else { return };
    let level = world
        .regions
        .get(&handle)
        .and_then(|r| r.info.as_ref())
        .map_or(20., |i| i.water_height);
    let objects = [-4., 0., 4.]
        .into_iter()
        .enumerate()
        .map(|(i, offset)| {
            let color = if i == 1 { [0.95, 0.28, 0.08, 1.] } else { [0.20, 0.18, 0.15, 1.] };
            let mut post = prim(
                99567 + i as u32,
                Vec3::new(X + offset, Y + 6., level + 0.05),
                Quat::IDENTITY,
                Vec3::new(0.12, 0.12, 1.35),
                shape(LL_PCODE_PATH_LINE, LL_PCODE_PROFILE_SQUARE, 100, 0, 0),
                te(color, 0, false, 0.),
                ExtraParams::default(),
                "",
            );
            post.update_flags |= crate::build::edits::FLAGS_PHANTOM;
            post
        })
        .collect();
    world.apply(NetEvent::ObjectUpdates { handle, objects });
}

pub(super) fn enabled(mode: &str) -> bool {
    mode.split(':').any(|s| matches!(s, "float-bank" | "mesh-bank"))
}

pub(super) fn mesh(mode: &str) -> bool {
    mode.split(':').any(|s| s == "mesh-bank")
}

fn bank_height(x: f32, y: f32) -> f32 {
    GRADE * (x - X - 0.24 * (y - Y))
}

pub(super) fn elevation(x: f32, y: f32, level: f32, authored: bool) -> f32 {
    let mut height = level + bank_height(x, y);
    if authored {
        // The mesh meets its native continuation exactly along all four edges.
        let border = (x - X + WIDTH / 2.).min(X + WIDTH / 2. - x).min(y - Y).min(Y + LENGTH - y);
        height -= 1.20 * (border / 2.).clamp(0., 1.);
    }
    height
}

pub(super) fn camera(authored: bool) -> (Vec3, Vec3) {
    if authored {
        (Vec3::new(114., 168., 23.8), Vec3::new(130., 185., 20.0))
    } else {
        (Vec3::new(117., 172., 21.85), Vec3::new(129., 184., 20.05))
    }
}

fn model() -> Model {
    let n = Vec3::new(-GRADE, 0.24 * GRADE, 1.).normalize();
    let mut vertices = Vec::new();
    for (u, v) in [(0., 0.), (1., 0.), (1., 1.), (0., 1.)] {
        let x = X + (u - 0.5) * WIDTH;
        let y = Y + v * LENGTH;
        vertices.push(Vertex {
            position: [x - X, y - Y, bank_height(x, y)],
            normal: n.to_array(),
            uv: [u, v],
            joints: [0; 4],
            weights: [0.; 4],
        });
    }
    Model {
        name: "Shoreline ramp".into(),
        submodel: 0,
        faces: vec![Face {
            vertices,
            indices: vec![0, 1, 2, 0, 2, 3],
            material: 0,
        }],
        skin: None,
        center: Vec3::ZERO,
        size: Vec3::ONE,
    }
}

// Use the same SL mesh asset encoding, scene streamer, transform and depth path
// as an ordinary uploaded static mesh. Only the offline transport is synthetic.
fn insert_mesh(scene: &mut Scene, level: f32) -> Result<aurora_net::objects::ObjectUpdate, aurora_assets::AssetError> {
    let mut ramp = model();
    ramp.normalize()?;
    let scale = ramp.size;
    let pos = Vec3::new(X, Y, level) + ramp.center;
    let lods = [Some(ramp.clone()), Some(ramp.clone()), Some(ramp.clone()), Some(ramp)];
    let asset = encode::asset(&lods, None, &import_mesh::process::Physics::default(), encode::Options::default())?;
    let header = aurora_assets::parse_mesh_header(&asset)?;
    scene.meshes.insert_local(BANK, Arc::new(asset), header, None);
    let sculpt = SculptParams {
        texture: BANK,
        sculpt_type: LL_SCULPT_TYPE_MESH,
    };
    Ok(prim(
        99564,
        pos,
        Quat::IDENTITY,
        scale,
        VolumeParams {
            sculpt: Some(sculpt),
            ..Default::default()
        },
        te([0.73, 0.54, 0.26, 1.], 0, false, 0.),
        ExtraParams {
            sculpt: Some(sculpt),
            ..Default::default()
        },
        "",
    ))
}

/// One real mesh face straddles the water at the inlet camera. Both sides of
/// the intersection use the same material and the ordinary alpha draw lists.
pub(super) fn install_blend_face(world: &mut World, scene: &mut Scene) {
    let Some(handle) = world.main_region else { return };
    let Some(level) = world.regions.get(&handle).and_then(|r| r.info.as_ref()).map(|r| r.water_height) else {
        return;
    };
    match insert_mesh(scene, level) {
        Ok(mut face) => {
            face.position = Vec3::new(115.5, 184., level);
            face.scale = Vec3::new(6., 7., 0.65);
            face.texture_entry = Some(te([0.72, 0.87, 1.0, 0.35], 0, false, 0.));
            face.update_flags |= crate::build::edits::FLAGS_PHANTOM;
            world.apply(NetEvent::ObjectUpdates {
                handle,
                objects: vec![face],
            });
        }
        Err(error) => log::warn!("water demo could not install the blended inlet face: {error}"),
    }
}

/// A faceted opaque outcrop uses the ordinary SL mesh streamer. The vertical
/// faces cross the water in front of a gentle native bank at the same level.
pub(super) fn install_ledge(world: &mut World, scene: &mut Scene) {
    let Some(handle) = world.main_region else { return };
    let Some(level) = world.regions.get(&handle).and_then(|r| r.info.as_ref()).map(|r| r.water_height) else {
        return;
    };
    let outline = [
        (-0.55, -0.31),
        (0.05, -0.52),
        (0.48, -0.28),
        (0.56, 0.18),
        (0.18, 0.50),
        (-0.42, 0.37),
    ];
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut triangle = |a: Vec3, b: Vec3, c: Vec3| {
        let n = (b - a).cross(c - a).normalize();
        for p in [a, b, c] {
            indices.push(vertices.len() as u32);
            vertices.push(Vertex {
                position: p.to_array(),
                normal: n.to_array(),
                uv: [p.x + 0.5, p.z + 0.5],
                joints: [0; 4],
                weights: [0.; 4],
            });
        }
    };
    let top = |x: f32, y: f32| Vec3::new(0.90 * x - 0.05, 0.94 * y, 0.40 + 0.19 * x - 0.12 * y);
    for (i, &(x, y)) in outline.iter().enumerate() {
        let (u, v) = outline[(i + 1) % outline.len()];
        let a = Vec3::new(x, y, -0.56);
        let b = Vec3::new(u, v, -0.56);
        let c = top(u, v);
        let d = top(x, y);
        triangle(a, b, c);
        triangle(a, c, d);
        triangle(Vec3::new(-0.04, 0., 0.55), d, c);
        triangle(Vec3::new(0., 0., -0.56), b, a);
    }
    if let Err(error) = insert_outcrop(scene, LEDGE, vertices, indices) {
        log::warn!("water demo could not install shoreline outcrop: {error}");
        return;
    }
    let sculpt = SculptParams {
        texture: LEDGE,
        sculpt_type: LL_SCULPT_TYPE_MESH,
    };
    let stones = [
        (99642, 111.0, 184.0, 0.66, 0.31, [2.8, 3.6, 3.2], [0.50, 0.33, 0.23, 1.]),
        (99643, 110.3, 181.6, 0.33, -0.27, [2.1, 2.5, 1.9], [0.61, 0.43, 0.28, 1.]),
        (99644, 111.9, 185.8, -0.08, 0.85, [2.4, 1.7, 1.6], [0.48, 0.36, 0.27, 1.]),
    ];
    let objects = stones
        .into_iter()
        .map(|(id, x, y, z, angle, size, color)| {
            prim(
                id,
                Vec3::new(x, y, level + z),
                Quat::from_rotation_z(angle),
                Vec3::from_array(size),
                VolumeParams {
                    sculpt: Some(sculpt),
                    ..Default::default()
                },
                te(color, 0, false, 0.),
                ExtraParams {
                    sculpt: Some(sculpt),
                    ..Default::default()
                },
                "",
            )
        })
        .collect();
    world.apply(NetEvent::ObjectUpdates { handle, objects });
}

// Return pre-normalisation placement so metric fixture dimensions survive the
// same encode/decode path as any resident mesh.
fn insert_outcrop(
    scene: &mut Scene,
    id: Uuid,
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
) -> Result<(Vec3, Vec3), aurora_assets::AssetError> {
    let mut model = Model {
        name: "Waterline outcrop".into(),
        submodel: 0,
        faces: vec![Face {
            vertices,
            indices,
            material: 0,
        }],
        skin: None,
        center: Vec3::ZERO,
        size: Vec3::ONE,
    };
    model.normalize()?;
    let placement = (model.center, model.size);
    let lods = [Some(model.clone()), Some(model.clone()), Some(model.clone()), Some(model)];
    let asset = encode::asset(&lods, None, &import_mesh::process::Physics::default(), encode::Options::default())?;
    let header = aurora_assets::parse_mesh_header(&asset)?;
    scene.meshes.insert_local(id, Arc::new(asset), header, None);
    Ok(placement)
}

pub(super) fn install_lap_corner(world: &mut World, scene: &mut Scene) {
    let crown = [
        Vec3::new(-2.75, -0.75, 0.62),
        Vec3::new(-2.00, -1.65, 0.55),
        Vec3::new(0.90, -1.45, 0.61),
        Vec3::new(1.10, 1.00, 0.76),
        Vec3::new(-1.45, 1.62, 0.79),
        Vec3::new(-2.55, 0.65, 0.68),
    ];
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut triangle = |a: Vec3, b: Vec3, c: Vec3| {
        let normal = (b - a).cross(c - a).normalize().to_array();
        for point in [a, b, c] {
            indices.push(vertices.len() as u32);
            vertices.push(Vertex {
                position: point.to_array(),
                normal,
                uv: point.truncate().to_array(),
                joints: [0; 4],
                weights: [0.; 4],
            });
        }
    };
    for (i, &a) in crown.iter().enumerate() {
        let b = crown[(i + 1) % crown.len()];
        let foot_a = a.truncate().extend(-0.65);
        let foot_b = b.truncate().extend(-0.65);
        triangle(foot_a, foot_b, b);
        triangle(foot_a, b, a);
        triangle(Vec3::new(-0.8, 0., 0.74), a, b);
        triangle(Vec3::new(-0.8, 0., -0.65), foot_b, foot_a);
    }
    place_lap_mesh(world, scene, LAP_LEDGE, 99645, vertices, indices);
}

// An opaque closed mesh wall five metres seaward of the surveyed, 1:16
// bank. Its short crossing triangles end above the bed. Contiguous lower
// triangles supply the footing. No marker, material name or object hint.
pub(super) fn install_cliff_bank(world: &mut World, scene: &mut Scene) {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut quad = |a: Vec3, b: Vec3, c: Vec3, d: Vec3| {
        for tri in [[a,b,c],[a,c,d]] {
            let n = (tri[1]-tri[0]).cross(tri[2]-tri[0]).normalize().to_array();
            for position in tri {
                indices.push(vertices.len() as u32);
                vertices.push(Vertex { position: position.to_array(), normal: n,
                    uv: [position.y, position.z], joints: [0;4], weights: [0.;4] });
            }
        }
    };
    let front = |y: f32, z: f32| Vec3::new(-5.0 + 0.12 * (0.7 * y).sin() - 0.045*z, y, z);
    let back = |y: f32, z: f32| Vec3::new(1.0, y, z);
    let heights = [-0.90, -0.48, -0.23, -0.08, 0.09, 0.34, 0.90, 1.60, 2.55];
    for i in -7..7 {
        let y = i as f32;
        let t = y+1.;
        for z in heights.windows(2) {
            let (a,b)=(z[0],z[1]);
            quad(front(t,a),front(y,a),front(y,b),front(t,b));
            quad(back(y,a),back(t,a),back(t,b),back(y,b));
            if i == -7 { quad(front(y,a),back(y,a),back(y,b),front(y,b)); }
            if i == 6 { quad(back(t,a),front(t,a),front(t,b),back(t,b)); }
        }
        quad(front(y,2.55),back(y,2.55),back(t,2.55),front(t,2.55));
        quad(front(t,-0.90),back(t,-0.90),back(y,-0.90),front(y,-0.90));
    }
    place_lap_mesh(world, scene, CLIFF_WALL, 99646, vertices, indices);
}

fn place_lap_mesh(world: &mut World, scene: &mut Scene, id: Uuid, local_id: u32, vertices: Vec<Vertex>, indices: Vec<u32>) {
    let Some(handle) = world.main_region else { return };
    let Some(level) = world.regions.get(&handle).and_then(|r| r.info.as_ref()).map(|r| r.water_height) else {
        return;
    };
    let (center, size) = match insert_outcrop(scene, id, vertices, indices) {
        Ok(placement) => placement,
        Err(error) => {
            log::warn!("water demo could not install the projecting ledge: {error}");
            return;
        }
    };
    let ledge = prim(
        local_id,
        LAP_CENTER.extend(level) + center,
        Quat::IDENTITY,
        size,
        VolumeParams {
            sculpt: Some(SculptParams {
                texture: id,
                sculpt_type: LL_SCULPT_TYPE_MESH,
            }),
            ..Default::default()
        },
        te([0.49, 0.42, 0.32, 1.], 0, false, 0.),
        ExtraParams::default(),
        "",
    );
    world.apply(NetEvent::ObjectUpdates {
        handle,
        objects: vec![ledge],
    });
}

pub(super) fn install(world: &mut World, scene: &mut Scene, authored: bool, shadow_bank: bool) {
    let Some(handle) = world.main_region else { return };
    let level = world
        .regions
        .get(&handle)
        .and_then(|r| r.info.as_ref())
        .map_or(20., |i| i.water_height);
    // Stationary waterline and reflection references. Their motion never stands
    // in for a wave and neither object declares a shoreline or an authored zone.
    let mut objects = vec![
        prim(
            99562,
            Vec3::new(126.1, 181.4, level + 0.085),
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            Vec3::new(0.33, 1.5, 1.5),
            shape(LL_PCODE_PATH_CIRCLE, LL_PCODE_PROFILE_CIRCLE, 175, 0, 0),
            te([0.87, 0.22, 0.07, 1.], 0, false, 0.),
            ExtraParams::default(),
            "",
        ),
        prim(
            99563,
            Vec3::new(122., 188., level + 0.37),
            Quat::IDENTITY,
            Vec3::new(0.17, 0.17, 2.4),
            shape(LL_PCODE_PATH_LINE, LL_PCODE_PROFILE_SQUARE, 100, 0, 0),
            te([0.24, 0.17, 0.1, 1.], 0, false, 0.),
            ExtraParams::default(),
            "",
        ),
    ];
    if shadow_bank {
        // The top of the 1.8 m post casts inland across dry native terrain.
        // The larger matte box gives the same light a near-vertical receiver.
        for (id, x, y, width, height) in [(99565, 149., 184., 0.72, 1.8), (99566, 145., 179., 2.3, 2.3)] {
            let base = elevation(x, y, level, authored);
            objects.push(prim(
                id,
                Vec3::new(x, y, base + height * 0.5 - 0.035),
                Quat::IDENTITY,
                Vec3::new(width, width, height),
                shape(LL_PCODE_PATH_LINE, LL_PCODE_PROFILE_SQUARE, 100, 0, 0),
                te([0.55, 0.55, 0.55, 1.], 0, false, 0.),
                ExtraParams::default(),
                "",
            ));
        }
    }
    if authored {
        match insert_mesh(scene, level) {
            Ok(object) => objects.push(object),
            Err(e) => log::warn!("offline shoreline ramp: {e}"),
        }
    }
    world.apply(NetEvent::ObjectUpdates { handle, objects });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bank_fixture_mesh_matches_native_surface_at_seam_and_lod_bounds() {
        let mut ramp = model();
        ramp.normalize().unwrap();
        let size = ramp.size;
        let center = ramp.center;
        for vertex in &ramp.faces[0].vertices {
            let p = Vec3::from_array(vertex.position) * size + center + Vec3::new(X, Y, 20.);
            assert!((elevation(p.x, p.y, 20., true) - p.z).abs() < 0.0001);
        }
        assert!((elevation(X, Y + 5., 20., false) - elevation(X, Y + 5., 20., true) - 1.2).abs() < 0.0001);
    }
}
