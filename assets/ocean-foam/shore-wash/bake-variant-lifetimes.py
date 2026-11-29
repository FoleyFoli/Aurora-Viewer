"""Rebuild the shoreline variant life maps from edited coverage and local hold/tear controls.

Run directly with Python, NumPy and Pillow. Each control is a brush centre (alongshore,
seaward), followed by its two radii, all in normalized stamp coordinates. Increasing
a hold keeps a fragment attached. Increasing a tear opens the film earlier.
"""
from pathlib import Path

import numpy as np
from PIL import Image, ImageFilter


ROOT = Path(__file__).resolve().parent

# Separate brush groups let the advancing lip and the receding islands age differently.
CONTROLS = {
    ("shoal", "advancing-lip"): (
        [(0.19, 0.40, 0.15, 0.22), (0.46, 0.48, 0.08, 0.26), (0.82, 0.39, 0.08, 0.18)],
        [(0.29, 0.59, 0.08, 0.17), (0.68, 0.44, 0.12, 0.23)],
    ),
    ("shoal", "backwash"): (
        [(0.20, 0.35, 0.11, 0.20), (0.56, 0.47, 0.18, 0.13), (0.82, 0.68, 0.08, 0.15)],
        [(0.34, 0.40, 0.12, 0.13), (0.65, 0.64, 0.12, 0.18)],
    ),
    ("islets", "advancing-lip"): (
        [(0.17, 0.31, 0.12, 0.14), (0.45, 0.63, 0.16, 0.15), (0.88, 0.39, 0.10, 0.23)],
        [(0.36, 0.36, 0.12, 0.19), (0.70, 0.47, 0.10, 0.19)],
    ),
    ("islets", "backwash"): (
        [(0.15, 0.31, 0.11, 0.21), (0.79, 0.43, 0.15, 0.15)],
        [(0.27, 0.54, 0.15, 0.18), (0.83, 0.59, 0.11, 0.18)],
    ),
    ("rake", "advancing-lip"): (
        [(0.26, 0.42, 0.14, 0.24), (0.52, 0.30, 0.09, 0.23), (0.77, 0.45, 0.10, 0.18)],
        [(0.13, 0.63, 0.10, 0.22), (0.62, 0.55, 0.14, 0.17)],
    ),
    ("rake", "backwash"): (
        [(0.64, 0.26, 0.14, 0.20), (0.42, 0.46, 0.12, 0.20), (0.23, 0.70, 0.12, 0.12)],
        [(0.42, 0.32, 0.11, 0.16), (0.75, 0.54, 0.16, 0.20)],
    ),
}


def brush_max(u, v, controls):
    merged = np.zeros(np.broadcast_shapes(u.shape, v.shape), dtype=float)
    for x, y, rx, ry in controls:
        field = np.exp(-0.5 * (((u - x) / rx) ** 2 + ((v - y) / ry) ** 2))
        np.maximum(merged, field, out=merged)
    return merged


def bake(motif, state, holds, tears):
    directory = ROOT / motif
    with Image.open(directory / f"{state}.png") as image:
        cover = np.asarray(image, dtype=float) / 255.0
        thick = np.asarray(image.filter(ImageFilter.GaussianBlur(9.0)), dtype=float) / 255.0
    rows, columns = cover.shape
    v = np.arange(rows)[:, None] / (rows - 1)
    u = np.arange(columns)[None, :] / (columns - 1)
    keep = brush_max(u, v, holds)
    open_early = brush_max(u, v, tears)
    life = np.sqrt(cover) * 0.27 + thick * 0.36 + keep * 0.34 - open_early * 0.23 - v * 0.12

    # Match decay at each age to the first pair, independent of the new silhouette.
    # Coverage-weighted ranks make clear gaps irrelevant to this calibration.
    with Image.open(ROOT / f"{state}.png") as first, Image.open(ROOT / f"{state}-life.png") as first_life:
        reference = np.bincount(np.asarray(first_life).ravel(), weights=np.asarray(first).ravel(), minlength=256)
    reference_rank = (reference.cumsum() - reference * 0.5) / reference.sum()
    visible = cover > 0.0
    order = np.argsort(life[visible], kind="stable")
    weights = cover[visible][order]
    ranks = (weights.cumsum() - 0.5 * weights) / weights.sum()
    values = np.empty(order.size, dtype=np.uint8)
    values[order] = np.rint(np.interp(ranks, reference_rank, np.arange(256))).astype(np.uint8)
    result = np.zeros((rows, columns), dtype=np.uint8)
    result[visible] = values
    Image.fromarray(result).save(directory / f"{state}-life.png", optimize=True)


if __name__ == "__main__":
    for (variant, phase), (hold, tear) in CONTROLS.items():
        bake(variant, phase, hold, tear)
