"""Render the two production wake fields against one verified set of optical inputs."""

import hashlib
from pathlib import Path
import sys

import numpy as np
from PIL import Image, ImageFilter

shared = Path(__file__).resolve().parents[1] / "wake-material-replay"
sys.path.insert(0, str(shared))
from gpu import Replay, NEW, OLD, D

REFERENCE = {
    "common.wgsl": "f2c2ea3193bfb673a6e613bf7944cd59eec18aad0c515b4a0b6477c3fc832af3",
    "env.wgsl": "d3d9274847e1992af1c0cf17e4e870ec97879ab3483274b423a00e66e5b6aba2",
    "ocean.wgsl": "3f12e4b3850320a2af078ce3c942f5e9bf912504989fb8943d2f8e409cc1583b",
    "ocean_spectral_build.wgsl": "c956c259d7306c8987e24ea231e333663c06fb5f63cad4af2567fff60533bf22",
    "ocean_distant.wgsl": "22185a691bf2d1474844d2fb4972d708600bc272362775111744562f5c97733b",
}


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def shape_replay(width, height):
    for name, reference in REFERENCE.items():
        if digest(NEW / name) != reference:
            raise ValueError(
                f"{name} differs from v32. This shape comparison requires common optics and FFTs."
            )
    before, after = OLD / "water_wake.wgsl", NEW / "water_wake.wgsl"
    if digest(before) == digest(after):
        raise ValueError("Both input stamp shaders are identical")
    return Replay(
        width, height, wake_sources=(before, after), surface_sources=(NEW, NEW)
    )


def read_field(r, index):
    size = r.size
    bits = D.queue.read_texture(
        {"texture": r.atlases[index], "origin": (0, 2 * size, 0)},
        {"bytes_per_row": size * 8, "rows_per_image": size},
        (size, size, 1),
    )
    return np.frombuffer(bits, np.float16).reshape(size, size, 4).astype(np.float32)


def height_at(r, h, x, y):
    # The atlas maps texel centers to chart coordinates with a half-texel offset.
    u = (x - r.origin[0]) * (r.size / r.ext) - 0.5
    v = (y - r.origin[1]) * (r.size / r.ext) - 0.5
    ix, iy = u.astype(int), v.astype(int)
    assert ix.min() >= 0 and iy.min() >= 0 and max(ix.max(), iy.max()) < r.size - 1
    du, dv = u - ix, v - iy
    a = (1 - du) * h[iy, ix] + du * h[iy, ix + 1]
    b = (1 - du) * h[iy + 1, ix] + du * h[iy + 1, ix + 1]
    return (1 - dv) * a + dv * b


def straight_profiles(r):
    # Sweep the same family of outward straight rays on each half of the field.
    # Measure uninterrupted crests and troughs independently across all rays.
    mph = 21
    astern = np.arange(4.0, 14.01, 0.25)
    slope, intercept = np.meshgrid(
        np.linspace(0.05, 0.45, 33), np.linspace(-1.0, 2.0, 25)
    )
    lateral = slope[..., None] * astern + intercept[..., None]
    results = []
    for frame in (63, 66, 69):
        r.set_frame(mph, frame, trail=True, hull_only=True)
        _, x, y, heading, *_ = r.poses[mph][frame]
        assert abs(heading - np.pi / 2) < 0.001
        grid = (np.arange(r.size) + 0.5) * (r.ext / r.size)
        grid_x, grid_y = np.meshgrid(grid + r.origin[0], grid + r.origin[1])
        # A fixed area includes both sides, the centerline and the outer field.
        survey = (
            (np.abs(grid_x - x) <= 8.0) & (y - grid_y >= 4.0) & (y - grid_y <= 14.0)
        )
        for version in range(2):
            field = read_field(r, version)
            spans = {}
            for sign, side in [(-1, "port"), (1, "starboard")]:
                z = height_at(r, field[:, :, 2], x + sign * lateral, y - astern)
                for polarity, elevations in [("crest", z), ("trough", -z)]:
                    for cm in (2, 3, 4, 5):
                        high = (elevations >= cm / 100.0) & (lateral > 0.65)
                        counts = np.zeros(slope.shape, dtype=int)
                        longest = 0
                        for cross_section in np.moveaxis(high, -1, 0):
                            counts = (counts + 1) * cross_section
                            longest = max(longest, counts.max())
                        spans[f"{side}_{polarity}_{cm}cm"] = (
                            max(0, int(longest) - 1) * 0.25
                        )
            strip = field[survey]
            results.append(
                {
                    "frame": frame,
                    "version": 32 + version,
                    "longest_span_metres": spans,
                    "strip_texels": int(survey.sum()),
                    "strip_rms_height_cm": 100
                    * float(np.sqrt(np.mean(strip[:, 2] ** 2))),
                    "strip_rms_gradient": float(
                        np.sqrt(np.mean(np.sum(strip[:, :2] ** 2, axis=1)))
                    ),
                    "strip_height_range_cm": [
                        100 * float(np.min(strip[:, 2])),
                        100 * float(np.max(strip[:, 2])),
                    ],
                }
            )
    for baseline, revised in zip(results[::2], results[1::2]):
        for side in ("port", "starboard"):
            for direction in ("crest", "trough"):
                name = f"{side}_{direction}_3cm"
                assert baseline["longest_span_metres"][name] >= 9.0, (
                    "reference wake missing"
                )
                assert revised["longest_span_metres"][name] <= 6.0, (
                    f"continuous {direction}"
                )
        assert (
            revised["strip_rms_height_cm"] >= 0.65 * baseline["strip_rms_height_cm"]
        ), "wake too weak"
    return results


def controls(r):
    results = []
    for low in [False, True]:
        for label, frame, disable in [
            ("wake disabled", 59, True),
            ("stopped and clear", 260, False),
        ]:
            r.set_frame(21, frame, low=low, without=disable)
            a, b = [r.draw(i) for i in range(2)]
            assert np.array_equal(a, b), label
            results.append(
                {
                    "label": label,
                    "low_sun": low,
                    "identical_pixels": a.shape[0] * a.shape[1],
                }
            )
    for mph, frame in [(7, 124), (21, 69), (21, 104)]:
        r.set_frame(mph, frame, debug=1, trail=True)
        x, y = [read_field(r, version) for version in range(2)]
        assert np.isfinite(x).all() and np.isfinite(y).all()
        assert np.array_equal(x[:, :, 3], y[:, :, 3]), "deposited optical depth changed"
        height_delta = int(np.count_nonzero(x[:, :, 2] != y[:, :, 2]))
        assert height_delta > 0 and np.any(x[:, :, 3] > 0)
        masks = [r.draw(index, boat=False)[:, :, 0] for index in range(2)]
        outside = (
            np.asarray(
                Image.fromarray(np.maximum(*masks)).filter(ImageFilter.MaxFilter(5))
            )
            == 0
        )
        r.set_frame(mph, frame, trail=True)
        a, b = [r.draw(i, boat=False) for i in range(2)]
        assert outside.any() and np.array_equal(a[outside], b[outside])
        results.append(
            {
                "label": "active wake",
                "mph": mph,
                "course_frame": frame,
                "nonzero_air_texels": int(np.count_nonzero(x[:, :, 3])),
                "different_deposited_air_texels": 0,
                "different_height_texels": height_delta,
                "identical_unaffected_pixels": int(outside.sum()),
            }
        )
    return results
