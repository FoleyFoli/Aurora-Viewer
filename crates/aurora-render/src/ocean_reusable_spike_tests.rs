//! Isolated GPU mapping proof; no production shader or water activation.
use crate::pipeline_cache::CachedPipelines;
use wgpu::util::DeviceExt;

fn mapping_shader() -> String {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let path = root.join("../../spikes/003-reusable-ocean/mapping.wgsl");
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("reading {}: {error}", path.display()))
}
const HARNESS: &str = r#"
struct Case { p_uv: vec4<f32>, rect: vec4<f32>, owner: vec4<f32>, controls: vec4<f32> }
@group(0) @binding(0) var<storage, read> cases: array<Case>;
@group(0) @binding(1) var<storage, read_write> result: array<vec4<f32>>;
@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= arrayLength(&cases)) { return; }
    let c = cases[id.x];
    result[id.x] = vec4<f32>(
        reusable_outer_source(c.p_uv.xy, c.rect, c.controls.x),
        reusable_near_source(c.p_uv.xy, c.p_uv.zw, u32(c.controls.y), c.owner, c.controls.x));
}
"#;
// Four vec4 lanes, matching WGSL storage alignment without implicit padding.
type Case = [[f32; 4]; 4];
fn cpu(c: Case) -> [f32; 4] {
    let [p, rect, owner, control] = c;
    let step = control[0];
    let flags = control[1] as u32;
    let mut out = [0.; 4];
    for axis in 0..2 {
        out[axis] = ((rect[axis] / step).floor() * step + p[axis]).clamp(rect[axis], rect[axis + 2]);
        out[axis + 2] = p[axis];
    }
    if ((flags & 1 != 0 && p[2] == 0.) || (flags & 2 != 0 && p[2] == 1.)) && p[1] != owner[1] && p[1] != owner[3] {
        out[3] = ((p[1] / step).floor() * step).clamp(owner[1], owner[3]);
    }
    if ((flags & 4 != 0 && p[3] == 0.) || (flags & 8 != 0 && p[3] == 1.)) && p[0] != owner[0] && p[0] != owner[2] {
        out[2] = ((p[0] / step).floor() * step).clamp(owner[0], owner[2]);
    }
    out
}
fn bits(p: [f32; 4]) -> [u32; 4] {
    p.map(|v| if v == 0. { 0 } else { v.to_bits() })
}
#[test]
fn water_ocean_reusable_spike_mapping_shader_lf_crlf() {
    let original = mapping_shader();
    for helper in [original.replace('\n', "\r\n"), original] {
        let source = format!(
            "{helper}
{HARNESS}"
        );
        let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
            .validate(&module)
            .unwrap();
    }
}
#[test]
fn water_ocean_reusable_spike_gpu_actual_mapping_and_ordered_edges() {
    let mut cases: Vec<Case> = Vec::new();
    for step in [4., 2.] {
        for lo in [[0., 0.], [-3.9, -7.9], [3.9, 7.9], [-257., 319.], [257., -319.]] {
            let rect = [lo[0], lo[1], lo[0] + 17.25, lo[1] + 11.5];
            for p in [
                [0., 0.],
                [2., 4.],
                [4., 2.],
                [16., 12.],
                [252., 256.],
                [256., 256.],
                lo,
                [rect[2], rect[3]],
            ] {
                for uv in [[0., 0.], [1., 1.], [0., 0.5], [1., 0.5], [0.5, 0.], [0.5, 1.], [0.5, 0.5]] {
                    for flags in [0., 1., 2., 4., 8., 15.] {
                        cases.push([[p[0], p[1], uv[0], uv[1]], rect, rect, [step, flags, 0., 0.]]);
                    }
                }
            }
        }
    }
    // True clipped endpoints and artificial endpoints on a tiny vertical seam.
    // Every quality's canonical samples, including thirds, must yield the same
    // ORDERED nonduplicate chain as the clamped template (not merely a set).
    let mut chains = Vec::new();
    for step in [4., 2.] {
        for (lo, hi) in [(-3.9, 13.1), (3.9, 19.1), (-7., 9.)] {
            let bounds = [0., lo, 4., hi];
            let outer_start = cases.len();
            for i in 0..=(256. / step) as usize {
                cases.push([[0., i as f32 * step, 0., 0.], bounds, bounds, [step, 1., 0., 0.]]);
            }
            let outer_end = cases.len();
            for n in [32, 48, 64, 96] {
                let mut ys = vec![lo, hi];
                for i in -192..=192 {
                    let y = (i as f64 * 64. / n as f64) as f32;
                    if y > lo && y < hi {
                        ys.push(y);
                    }
                }
                // An artificial partition endpoint must collapse, not survive.
                ys.push(5.25);
                ys.sort_by(f32::total_cmp);
                ys.dedup();
                let near_start = cases.len();
                for y in ys {
                    cases.push([[0., y, 0., 0.5], bounds, bounds, [step, 1., 0., 0.]]);
                }
                chains.push((outer_start..outer_end, near_start..cases.len()));
            }
        }
    }
    // Tiny clipped two-dimensional template: GPU-produced duplicates must
    // create zero-area triangles, never flips or coverage loss.
    let mut grids = Vec::new();
    for step in [4., 2.] {
        let bounds = [3.9, -3.9, 7.1, -0.5];
        let start = cases.len();
        for y in 0..4 {
            for x in 0..4 {
                cases.push([[x as f32 * step, y as f32 * step, 0.5, 0.5], bounds, bounds, [step, 0., 0., 0.]]);
            }
        }
        grids.push((start, bounds));
    }
    let _lock = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    eprintln!("reusable mapping GPU {:?}, cases={}", adapter.get_info(), cases.len());
    let helper = mapping_shader();
    let source = format!(
        "{helper}
{HARNESS}"
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("test-only reusable mapping"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&cases),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let size = cases.len() as u64 * 16;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: input.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: output.as_entire_binding(),
            },
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups((cases.len() as u32).div_ceil(64), 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &read, 0, size);
    queue.submit([encoder.finish()]);
    read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let mapped = read.get_mapped_range(..).unwrap();
    let values = crate::readback::f32x4s(&mapped);
    for (i, c) in cases.iter().copied().enumerate() {
        assert_eq!(bits(values[i]), bits(cpu(c)), "actual helper mismatch case{i}: {c:?}");
        if c[3][1] == 0. {
            assert_eq!(&bits(values[i])[2..], &bits([0., 0., c[0][0], c[0][1]])[2..], "flags0 identity");
        }
    }
    for (outer, near) in chains {
        let chain = |range: std::ops::Range<usize>, axis: usize| {
            let mut v = range.map(|i| values[i][axis]).collect::<Vec<_>>();
            assert!(v.windows(2).all(|p| p[0] <= p[1]), "nonmonotone edge");
            v.dedup();
            v.into_iter().map(f32::to_bits).collect::<Vec<_>>()
        };
        assert_eq!(chain(outer.clone(), 1), chain(near, 3), "ordered shared edge differs");
        assert!(
            values[outer.end - 1][1] == values[outer.end - 2][1],
            "clamped duplicate row retained"
        );
    }
    for (start, bounds) in grids {
        let mut area = 0.;
        let mut degenerate = 0;
        for y in 0..3 {
            for x in 0..3 {
                let a = start + y * 4 + x;
                for tri in [[a, a + 1, a + 5], [a, a + 5, a + 4]] {
                    let p = tri.map(|i| [f64::from(values[i][0]), f64::from(values[i][1])]);
                    let signed = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[1][1] - p[0][1]) * (p[2][0] - p[0][0]);
                    assert!(signed >= 0., "GPU clamp inverted a triangle");
                    if signed == 0. {
                        degenerate += 1;
                    }
                    area += signed * 0.5;
                }
            }
        }
        let expected = (f64::from(bounds[2]) - f64::from(bounds[0])) * (f64::from(bounds[3]) - f64::from(bounds[1]));
        assert!((area - expected).abs() < 1e-10, "GPU clipped coverage {area} vs {expected}");
        assert!(degenerate > 0, "duplicate rows must produce actual zero-area triangles");
    }
    drop(mapped);
    read.unmap();
}
