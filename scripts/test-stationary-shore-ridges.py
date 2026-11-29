#!/usr/bin/env python3
"""Check recurrent curvature along the wet side of a native rock-inlet survey.

From the source directory, with numpy, wgpu-py and Vulkan installed:
  python scripts/test-stationary-shore-ridges.py --output stationary-ridges.json
  python scripts/test-stationary-shore-ridges.py --baseline OLD/crates/aurora-render/src/shaders

The accompanying fixture freezes the production shoreward::chart() output. It
contains a clockwise rocky contour centred at (256, 256) and two rising banks.
The shader is the actual coastal wave shader from the viewer. Curvature here is
the spatial derivative of the coastal height gradient. Sharp tracks that brighten
and darken in place remain visible in its time-domain RMS. This measures the
coastal component independently of the background FFT, foam and optical shader.
"""
import argparse
import gzip
import hashlib
import importlib.util
import json
from pathlib import Path

import numpy as np
import wgpu


DIRECTORY = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('shore_probe', DIRECTORY / 'test-shore-travel.py')
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)

ROCK = np.array([(-9,-3),(-3,-6),(5,-4),(10,-1),(11,2),(4,5),(-7,5),(-10,2)]) + 256.
PITCH = 0.4
TIMES = np.arange(28) * 0.93


def wet_samples(x, y):
    inside = np.zeros(x.shape, dtype=bool)
    for (ax, ay), (bx, by) in zip(ROCK, np.roll(ROCK, -1, axis=0)):
        if ay != by:
            inside ^= ((ay > y) != (by > y)) & (x < ax + (y - ay) * ((bx - ax) / (by - ay)))
    return ~inside & (x < 298.) & (y > 212.)


def measure(device, shaders, chart):
    kernel = probe.kernel(shaders)
    # The first output already holds the true gradient of the weighted height.
    # Skip unused history, wetness and contact evaluation in this diagnostic.
    end = kernel.index('    let history=shore_history_height(cos(coast.phase)')
    kernel = kernel[:end] + '''    out[g.x]=Measurement(vec4f(height,grad,coast.distance),
        vec4f(0.),vec4f(0.),vec4f(0.));
}'''
    run = probe.bind_kernel(device, shaders, kernel)
    axis = 222. + np.arange(171) * PITCH
    x, y = np.meshgrid(axis, axis)
    rows = np.zeros((x.size, 12), dtype='f4')
    rows[:, :2] = np.column_stack((x.ravel(), y.ravel()))
    rows[:, 3] = 2.  # Shared live macro amplitude. The micro band is a separate optical field.
    rows[:, 4:6] = probe.incident
    rows[:, 6] = 1.  # Live swell length.
    height2 = np.zeros_like(x)
    curvature2 = np.zeros_like(x[1:-1, 1:-1])
    marked = np.zeros(curvature2.shape, dtype='i4')
    for seconds in TIMES:
        rows[:, 2] = -1. - seconds  # The live, periodic shader clock encoding.
        sample = run(chart, rows)[:, 0].reshape(*x.shape, 4)
        height2 += sample[:, :, 0]**2
        slope = sample[:, :, 1:3]
        dx = (slope[1:-1, 2:] - slope[1:-1, :-2]) / (2 * PITCH)
        dy = (slope[2:, 1:-1] - slope[:-2, 1:-1]) / (2 * PITCH)
        hessian2 = np.sum(dx**2 + dy**2, axis=-1)
        curvature2 += hessian2
        marked += hessian2 > 0.12**2
    distance = sample[1:-1, 1:-1, 3]
    water = wet_samples(x, y)[1:-1, 1:-1] & (distance > 1.) & (distance < 35.)
    xx, yy = x[1:-1, 1:-1], y[1:-1, 1:-1]
    ridge = water & (abs(xx - 280.) <= 3.0) & (abs(yy - 242.8) <= 3.0)
    curvature = np.sqrt(curvature2 / len(TIMES))
    height = np.sqrt(height2[1:-1, 1:-1] / len(TIMES))

    def stats(mask):
        loc = np.unravel_index(np.argmax(np.where(mask, curvature, -1.)), mask.shape)
        return {
            'world_points': int(mask.sum()),
            'mean_time_rms_height_m': float(height[mask].mean()),
            'time_rms_curvature_p50_p95_p99_max_per_m': np.quantile(curvature[mask], [.5,.95,.99,1.]).tolist(),
            'maximum_location_m': [float(xx[loc]),float(yy[loc])],
            'points_above_0p12_per_m_at_least_half_of_all_phases': int(np.sum(mask & (marked >= len(TIMES) // 2))),
        }
    return {'shore_shader_sha256': hashlib.sha256((shaders/'shoreward_wave.wgsl').read_bytes()).hexdigest(),
            'visible_inlet': stats(water), 'rock_bank_competition': stats(ridge)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--baseline', type=Path, help='Optional v45 shader directory')
    parser.add_argument('--output', type=Path)
    args = parser.parse_args()
    shaders = DIRECTORY.parent/'crates/aurora-render/src/shaders'
    data = gzip.decompress((DIRECTORY/'stationary-rock-inlet.rgba32f.gz').read_bytes())
    chart = np.frombuffer(data, dtype='<f4').reshape(-1, 128, 4)
    adapter = wgpu.gpu.request_adapter_sync()
    device = adapter.request_device_sync()
    result = {
        'model': 'Native WGSL weighted coastal height and analytical slopes. Two-axis central differences at 0.4 m, then RMS of the slope derivatives over wave phase. Unsupported, dry and <=1 m shore-distance samples excluded. Optical normals, the offshore FFT and full-color rendering are measured separately.',
        'fixture': 'Production chart() on a 128x128 four-metre grid. An irregular mesh island with eight edges and two terrain margins around a known plane at 20 m. Mesh inland relief = 1 m. Native producer accepted the contour, rock-front corner tile count = 0.',
        'rock_vertices_m': ROCK.tolist(),
        'bed_height_m': 'max(20+0.18*(x-298),20+0.18*(212-y)) at cell centres',
        'world_limits_xy_m': [222.,290.], 'survey_sha256': hashlib.sha256(data).hexdigest(),
        'live_macro_amplitude': 2., 'swell_length_scale': 1., 'angular_state': 'periodic live 4096 s clock',
        'incident_heading': probe.incident.tolist(), 'sampled_seconds': TIMES.tolist(),
        'adapter': adapter.info.get('device',''), 'current': measure(device, shaders, chart),
    }
    case = result['current']['visible_inlet']
    assert case['time_rms_curvature_p50_p95_p99_max_per_m'][-1] < .11, case
    assert case['mean_time_rms_height_m'] > .04, case
    assert case['points_above_0p12_per_m_at_least_half_of_all_phases'] == 0, case
    if args.baseline:
        result['baseline'] = measure(device, args.baseline, chart)
    formatted = json.dumps(result, indent=2)
    print(formatted)
    if args.output:
        args.output.write_text(formatted+'\n')


if __name__ == '__main__':
    main()
