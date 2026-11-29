"""Measure the real displaced shoreline mesh and assemble two synchronized GPU replays."""
import argparse
import hashlib
import json
import subprocess
from dataclasses import dataclass
from functools import lru_cache
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFont

FPS = 12
COUNT = 120
N = 128
EXTENT = 12.0
STEP = EXTENT / N
GRADE = 1.0 / 16.0
ROCK = np.array([
    [-2.75, -.75], [-2., -1.65], [.9, -1.45],
    [1.1, 1.], [-1.45, 1.62], [-2.55, .65],
])
STATIONS = [('Approach', 0), ('Flank', 1), ('Lee', 2)]
CAMERA_CROP = (53,80,333,240)


def stations():
    """Take one geometry sample 12 cm outward from the centre of each face."""
    for name, i in STATIONS:
        a = ROCK[i]
        b = ROCK[(i + 1) % len(ROCK)]
        tangent = (b - a) / np.linalg.norm(b - a)
        outward = np.array([tangent[1], -tangent[0]])
        yield name, .5 * (a + b) + .12 * outward


def heights(directory):
    frames = []
    for i in range(COUNT):
        path = directory / f'height-{i:03}.i16'
        data = np.fromfile(path, dtype='<i2')
        if data.size != N * N:
            raise ValueError(f'Incomplete top-down surface map in {path}')
        frames.append(data.reshape(N, N))
    return np.stack(frames)


def sample(grid, xy):
    # GPU orthographic pixels have their centres at half-texel offsets, +Y up.
    xp = (xy[0] / EXTENT + .5) * N - .5
    yp = (.5 - xy[1] / EXTENT) * N - .5
    x = int(np.floor(xp))
    y = int(np.floor(yp))
    u, v = xp - x, yp - y
    samples = np.stack([grid[:, y, x], grid[:, y, x+1], grid[:, y+1, x], grid[:, y+1, x+1]], axis=-1)
    if (samples == np.iinfo(np.int16).min).any():
        raise ValueError('Gauge outside the tessellated surface')
    weights = np.array([(1-u)*(1-v), u*(1-v), (1-u)*v, u*v])
    return .001 * (samples @ weights)


@dataclass
class Boundary:
    heights: np.ndarray
    rows: np.ndarray
    water: np.ndarray
    measurable: np.ndarray
    cuts: np.ndarray


def boundary(grid):
    x = (np.arange(N) + .5) * STEP - .5 * EXTENT
    y = .5 * EXTENT - (np.arange(N) + .5) * STEP
    xy = np.dstack(np.meshgrid(x, y))
    rock = np.ones((N, N), dtype=bool)
    for a, b in zip(ROCK, np.roll(ROCK, -1, axis=0)):
        # Convex, CCW triangle fan. Exclude solid rock from water ownership.
        edge = b - a
        delta = xy - a
        rock &= edge[0] * delta[:, :, 1] - edge[1] * delta[:, :, 0] >= 0
    clearance = .001 * grid.astype(float) - GRADE * x[None, None, :]
    valid = grid != np.iinfo(np.int16).min
    wet = (clearance >= 0) & valid
    cuts = np.full((COUNT, N), np.nan)
    for i in range(COUNT):
        for j in np.where(~rock.any(axis=1))[0]:
            row = clearance[i, j]
            crosses = (row[:-1] >= 0) & (row[1:] < 0) & valid[i,j,:-1] & valid[i,j,1:]
            edges = np.flatnonzero(crosses)
            if len(edges):
                k = edges[-1]
                cuts[i, j] = x[k] + STEP * row[k] / (row[k] - row[k+1])
    return Boundary(grid, y, wet & ~rock, valid & ~rock, cuts)


def stats(values):
    return {
        'min': float(np.min(values)), 'mean': float(np.mean(values)), 'max': float(np.max(values)),
        'p05': float(np.quantile(values, .05)), 'p95': float(np.quantile(values, .95)),
    }


def peaks(values):
    return np.flatnonzero((values[1:-1] >= values[:-2]) & (values[1:-1] > values[2:])) + 1


def evidence(bounds):
    a, b = bounds
    local = [{name: sample(f.heights, xy) for name, xy in stations()} for f in bounds]
    candidates = peaks(local[1]['Approach'])
    candidates = candidates[(candidates >= FPS) & (candidates < COUNT-FPS)]
    crest = int(candidates[np.argmax(local[1]['Approach'][candidates])])
    open_rows = (np.abs(b.rows) > 2.) & (np.abs(b.rows) < 4.8)
    delta = b.cuts[:, open_rows] - a.cuts[:, open_rows]
    measured = a.measurable & b.measurable
    changed = (a.water != b.water) & measured
    change = changed.sum(axis=(1,2)) / measured.sum(axis=(1,2))
    result = {
        'wave_clock': 'Macro amplitude 1, micro 0.65, 12 Hz, 120 synchronized native frames.',
        'grade': GRADE,
        'fixture': {
            'type': 'Controlled native GPU renderer fixture; both revisions use the same camera and dry materials.',
            'rendering': 'Shipped water vertex, water color, depth mask and fs_terrain; receiver on opaque rock '
                         'uses the terrain material entry point; planar rock reflection uses a fixed test material.',
            'foam': 'The second half enables the shipped shoreline foam art and animation. The separate open-ocean '
                    'foam-history input remains zero. No vessel or live alpha-blend scenes are exercised.',
        },
        'geometry_measurement': {
            'spacing_m': STEP, 'extent_m': EXTENT, 'source_mesh_spacing_m': .25,
            'description': 'Signed height above mean water, in millimetres, from an overhead projection of '
                           'the production-displaced water vertices. Compare to the known planar bed. '
                           'Rock footprint excluded from projected ownership. Gauge head includes the '
                           'attenuated offshore component and the local shore wave.',
        },
        'corner_polygon_m': ROCK.tolist(),
        'selected_arrival': {
            'v43_approach_peak_s': crest / FPS,
            'method': 'Largest v43 local maximum at the approach gauge leaving one second on either end. '
                      'Report the nearest local maximum within 1.5 s that clears both mean level and bed by 2 mm. '
                      'This describes one crest, not a universal propagation time.',
        },
        'open_bank_inland_front_change_m': {
            'peak_absolute': float(np.nanmax(abs(delta))),
            'rms': float(np.sqrt(np.nanmean(delta**2))),
            'valid_row_frames': int(np.isfinite(delta).sum()),
            'sample_rows_abs_y_between_m': [2., 4.8],
        },
        'visible_water_ownership_changed_fraction': float(changed.sum()/measured.sum()),
        'projected_ownership_denominator': 'Cells covered by both projected meshes, excluding solid rock.',
        'gauges': {}, 'open_bank_rows': {}, 'capture_inputs': {},
    }
    # At one time, describe how far ahead the leading sections of the bank
    # are relative to the lagging ones. Percentiles avoid relying on one cell.
    spreads = {}
    for version, bound in zip(('v42','v43'), bounds):
        low, high = np.nanquantile(bound.cuts[:, open_rows], [.05,.95], axis=1)
        spread = high - low
        spreads[version] = {
            'time_average_m': float(np.nanmean(spread)),
            'at_selected_approach_crest_m': float(spread[crest]),
        }
    result['along_bank_front_variation'] = {
        'measure': 'At each frame, p95 minus p05 of inland waterline X across the same open rows, '
                   '2 to 4.8 m from either side of the rock centre. The mean covers the full 10 seconds.',
        'values': spreads,
    }
    for name, xy in stations():
        entry = result['gauges'][name] = {'xy_m': xy.tolist(), 'surface_height_m': {}}
        for version, series in zip(('v42', 'v43'), local):
            values = series[name]
            near = peaks(values)
            submerged_crest = values[near] > max(0., GRADE * xy[0]) + .002
            near = near[(abs(near - crest) <= 1.5 * FPS) & submerged_crest]
            peak = int(near[np.argmin(abs(near - crest))]) if len(near) else None
            entry['surface_height_m'][version] = {
                'heights_m': np.round(values,5).tolist(), 'range': stats(values),
                'selected_crest_s': None if peak is None else peak / FPS,
                'selected_crest_height_m': None if peak is None else float(values[peak]),
                'fraction_surface_above_3cm': float(np.mean(values > .03)),
                'fraction_surface_above_local_bed': float(np.mean(values > xy[0]*GRADE)),
                'frames_wet_at_gauge': int(np.count_nonzero(values > xy[0]*GRADE)),
            }
    for y0 in (-4., -2.5, 2.5, 4.):
        j = np.argmin(abs(b.rows - y0))
        key = str(round(float(b.rows[j]),4))
        result['open_bank_rows'][key] = {
            version: np.round(f.cuts[:,j],4).tolist() for version, f in zip(('v42','v43'), bounds)
        }
    selected = int(np.argmax(change))
    result['still_frame'] = {
        'index': selected, 'time_s': selected / FPS,
        'selection': 'Largest area of changed water ownership in the fixed overhead projection.',
    }
    return result, selected


@lru_cache
def font(size, bold=False):
    candidates = ('DejaVuSans-Bold.ttf', 'C:/Windows/Fonts/segoeuib.ttf') if bold else (
        'DejaVuSans.ttf', 'C:/Windows/Fonts/segoeui.ttf')
    for path in candidates:
        try:
            return ImageFont.truetype(path, size)
        except OSError:
            continue
    return ImageFont.load_default(size=size)


PAPER = '#f5f3ed'
INK = '#15343a'
MUTED = '#456263'


def label(draw, x, y, value, size=18, bold=False, color=INK):
    draw.text((x, y), value, font=font(size, bold), fill=color, anchor='lt')


def footprint(grid, index, w, h):
    # Preserve a common metric scale on both axes. Resample the actual continuous
    # surface before checking bed intersection; resampling a binary mask can
    # introduce an artificial partial-water fringe.
    xmin, xmax = -5.65, 4.35
    ymax = (xmax - xmin) * h / w * .5

    def pixel(point):
        return (
            round((point[0] - xmin) / (xmax - xmin) * (w-1)),
            round((ymax - point[1]) / (2*ymax) * (h-1)),
        )

    xp, yp = np.linspace(xmin, xmax, w), np.linspace(ymax, -ymax, h)
    u = np.clip((xp / EXTENT + .5) * N - .5, 0, N - 1.01)
    v = np.clip((.5 - yp / EXTENT) * N - .5, 0, N - 1.01)
    ix, iy = u.astype(int), v.astype(int)
    fu, fv = u - ix, (v - iy)[:,None]
    z = grid[index].astype(float) * .001
    upper = (1-fu)*z[iy[:,None],ix] + fu*z[iy[:,None],ix+1]
    lower = (1-fu)*z[iy[:,None]+1,ix] + fu*z[iy[:,None]+1,ix+1]
    wet = (1-fv)*upper + fv*lower >= GRADE*xp[None,:]
    rgb = np.empty((h,w,3),dtype='uint8')
    rgb[:] = [184,156,124]
    rgb[wet] = [62,128,141]
    edge = np.zeros_like(wet)
    edge[:,1:] = wet[:,1:] != wet[:,:-1]
    rgb[edge | np.roll(edge, 1, axis=1)] = [187,235,231]
    out = Image.fromarray(rgb)
    draw = ImageDraw.Draw(out)
    ux, _ = pixel((0,0))
    for top in range(3,h,12):
        draw.line((ux,top,ux,min(top+5,h)),fill='#f3e5c6',width=1)
    draw.polygon([pixel(p) for p in ROCK],fill='#514e43',outline='#373a34',width=2)
    draw.text((9, 8), 'Sea', font=font(14, True), fill='#ffffff', anchor='lt', stroke_width=1, stroke_fill='#386269')
    draw.text((w-10, 8), 'Land', font=font(14, True), fill='#382f29', anchor='rt')
    scale = round(w / (xmax-xmin))
    draw.line((11, h-13, 11+scale, h-13), fill='#ffffff', width=2)
    for tick in (11, 11+scale):
        draw.line((tick,h-16,tick,h-10), fill='#ffffff', width=2)
    draw.text((18+scale,h-13), '1 m', font=font(12), fill='#ffffff', anchor='lm')
    return out


def camera_image(directory, index):
    with Image.open(directory / f'shore-{index:02}.ppm') as src:
        return src.convert('RGB').crop(CAMERA_CROP)


def color_difference(first, second):
    # Compare exactly the crop displayed above each footprint. File RGBs are
    # gamma-encoded capture values, so the threshold uses integer code values.
    fractions = []
    for i in range(COUNT):
        left = np.asarray(camera_image(first, i), dtype=np.int16)
        right = np.asarray(camera_image(second, i), dtype=np.int16)
        delta = np.max(abs(left - right), axis=2)
        fractions.append(np.mean(delta >= 6))
    return {'threshold': 'maximum channel change >= 6/255, displayed camera crop',
            'mean_changed_fraction': float(np.mean(fractions)),
            'max_changed_fraction': float(np.max(fractions))}


def render(directories, bounds, index, foam):
    image = Image.new('RGB',(1080,786),PAPER)
    draw = ImageDraw.Draw(image)
    label(draw,24,18,'One lap around a rock corner',32,True)
    mode = 'on' if foam else 'off'
    label(draw,25,62,f'Controlled renderer fixture    ·    foam {mode}    ·    shared clock {index/FPS:.2f} s',18,color=MUTED)
    for k,(version, path) in enumerate(zip(('v42','v43'), directories)):
        x = 24 + 527*k
        label(draw,x,101,version,23,True)
        crop = camera_image(path, index)
        image.paste(crop.resize((504,288),Image.Resampling.LANCZOS),(x,137))
        image.paste(footprint(bounds[k].heights, index, 504, 258),(x,468))
    label(draw,24,438,'Water footprint from above',17,True)
    label(draw,24,744,'Blue marks water over the sloping bed. The dashed line is the shoreline at rest.',17,color=MUTED)
    label(draw,24,767,'Both views use the same displaced mesh. The rock footprint is shown in charcoal.',15,color=MUTED)
    return image


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('before', type=Path)
    parser.add_argument('after', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--before-foam', type=Path)
    parser.add_argument('--after-foam', type=Path)
    args = parser.parse_args()
    dirs = [args.before, args.after]
    foam_dirs = [args.before_foam, args.after_foam]
    if bool(foam_dirs[0]) != bool(foam_dirs[1]):
        parser.error('Provide foam captures for both revisions')
    args.output.mkdir(parents=True,exist_ok=True)
    output = args.output / 'Traveling-Lap-v43'
    bounds = [boundary(heights(p)) for p in dirs]
    result, selected = evidence(bounds)
    result['camera_rgb_foam_off_v42_vs_v43'] = color_difference(*dirs)
    if all(foam_dirs):
        result['foam_toggle_max_geometry_difference_mm'] = {}
        result['foam_toggle_camera_rgb'] = {
            v: color_difference(clear, foamy) for v, clear, foamy in zip(('v42','v43'), dirs, foam_dirs)
        }
        for version, directory, bound in zip(('v42','v43'), foam_dirs, bounds):
            diff = heights(directory).astype('i4') - bound.heights.astype('i4')
            result['foam_toggle_max_geometry_difference_mm'][version] = int(np.max(abs(diff)))
    for version, directory in zip(('v42','v43'), dirs):
        digest_file = directory / 'inputs.txt'
        if digest_file.is_file():
            result['capture_inputs'][version] = {
                row.split()[-1].replace('\\','/').split('/')[-1]: row.split()[0]
                for row in digest_file.read_text().splitlines()
            }
        atlas_file = directory / 'chart.rgba32f'
        if atlas_file.is_file():
            atlas = atlas_file.read_bytes()
            result['capture_inputs'].setdefault(version, {})
            result['capture_inputs'][version]['survey_texture_sha256'] = hashlib.sha256(atlas).hexdigest()
            if len(atlas) > 193 * N * 16:
                result['capture_inputs'][version]['corner_tail_sha256'] = hashlib.sha256(atlas[193*N*16:]).hexdigest()
    render(dirs, bounds, selected, False).save(output.with_suffix('.png'),optimize=True)
    cmd = [
        'ffmpeg', '-v', 'error', '-y', '-f', 'rawvideo', '-pix_fmt', 'rgb24',
        '-s', '1080x786', '-r', str(FPS), '-i', '-', '-an', '-vcodec', 'libx264',
        '-preset', 'veryfast', '-pix_fmt', 'yuv420p', '-crf', '18', '-movflags', '+faststart',
        str(output.with_suffix('.mp4')),
    ]
    with subprocess.Popen(cmd, stdin=subprocess.PIPE) as process:
        for i in range(COUNT):
            foam = bool(all(foam_dirs) and i >= COUNT//2)
            frame = render(foam_dirs if foam else dirs, bounds, i, foam)
            process.stdin.write(frame.tobytes())
        process.stdin.close()
        if process.wait() != 0:
            raise RuntimeError('ffmpeg failed')
    output.with_suffix('.json').write_text(json.dumps(result, indent=2, allow_nan=False) + '\n')
    print(json.dumps({k:result[k] for k in (
        'open_bank_inland_front_change_m','visible_water_ownership_changed_fraction','still_frame')}, indent=2))


if __name__ == '__main__':
    main()
