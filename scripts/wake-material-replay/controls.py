import numpy as np
from PIL import Image, ImageFilter


def measure(replay):
    # Compare untouched water from an active frame. The two-pixel buffer around the atlas
    # footprint also excludes shader derivative quads along the boundary.
    replay.set_frame(21, 64, False, debug=1)
    masks = [replay.draw(i, boat=False)[:, :, 0] for i in range(2)]
    occupied = np.maximum(*masks)
    outside = (
        np.asarray(Image.fromarray(occupied).filter(ImageFilter.MaxFilter(5))) == 0
    )
    replay.set_frame(21, 64, False)
    before, after = [replay.draw(i, boat=False) for i in range(2)]
    e = np.abs(before[outside].astype(int) - after[outside])
    assert outside.sum() > 100
    result = [
        dict(
            label="no vessel gradients, height or foam in an active frame",
            pixels_tested=int(outside.sum()),
            max_error_rgb8=int(e.max()),
            pixels_different=int(np.any(e, axis=1).sum()),
        )
    ]
    # Disable only the direct reflected solar lobe and measure where that subtraction changes the output.
    # Surface diffuse, sky illumination, underwater lighting and material sampling stay fixed.
    low = True
    replay.set_frame(21, 62, low, debug=3, grazing=True)
    mask_new = replay.draw(1, boat=False)[:, :, 0]
    dense = mask_new >= 150
    samples = []
    for mode in [0, 2]:
        replay.set_frame(21, 62, low, debug=mode, grazing=True)
        samples.append([replay.draw(v, boat=False) for v in range(2)])

    def linear(im):
        s = im.astype("float32") / 255
        return np.where(s <= 0.04045, s / 12.92, ((s + 0.055) / 1.055) ** 2.4)

    n = []
    for i in range(2):
        delta = (linear(samples[0][i]) - linear(samples[1][i])) @ np.array(
            [0.2126, 0.7152, 0.0722]
        )
        n.append(delta)
    area = dense & (n[0] > 0.0001)
    result.append(
        dict(
            label="grazing sun, direct solar lobe in a matched subset of foamy pixels",
            v32_min_coverage_srgb8=150,
            bright_v31_min_linear=0.0001,
            selected_pixels=int(area.sum()),
            v31_mean_linear=float(n[0][area].mean()),
            v32_mean_linear=float(n[1][area].mean()),
        )
    )
    return result


if __name__ == "__main__":
    from gpu import Replay

    print(measure(Replay(704, 396)))
