"""Bake the linear ocean, vessel and shoreline foam texture array layers.

Authoring tool only. Requires Pillow. The layers and their ten mips are embedded in the viewer.
Input attribution and license are in assets/ocean-foam and NOTICE.md.
"""

import math
from pathlib import Path

from PIL import Image, ImageChops, ImageFilter


ASSETS = Path(__file__).resolve().parents[1] / "assets" / "ocean-foam"
SIZE = 512


def main():
    with Image.open(ASSETS / "Foam2.png") as source:
        # Let the reconstruction filter see the opposite side of the repeat.
        width, height = source.size
        tiles = Image.new("L", (3 * width, 3 * height))
        for y in range(3):
            for x in range(3):
                tiles.paste(source, (x * width, y * height))
        ranks = tiles.resize((3 * SIZE, 3 * SIZE), Image.Resampling.BICUBIC)
        ranks = ranks.crop((SIZE, SIZE, 2 * SIZE, 2 * SIZE))

    bake(ranks, (209, 192, 173, 137), "crest-film.rgba8")

    # Extract coverage on the original 2K source before decimating. Thresholds
    # match the mean covered areas of the Crest tile so the two can crossfade.
    with Image.open(ASSETS / "Foam001_2K-JPG_Opacity.jpg") as opacity:
        bake(opacity.convert("L"), (110, 77, 38, 11), "vessel-film.rgba8")

    # Store timing as coverage × life so filtering across clear holes and
    # empty margins preserves the lifetime of the material that is present.
    for index, variant in enumerate(("", "shoal", "islets", "rake")):
        layer = "shore-wash" if index == 0 else f"shore-wash-{index}"
        bake_shore(ASSETS / "shore-wash" / variant, layer)

    bake_contact_film()


def wrap_study(image):
    # Crossfade overlapping source margins in each axis. At the actual wrap
    # boundary the two neighbours come from consecutive pixels in the source.
    def blend_edge(source):
        width, height = source.size
        period = width * 13 // 16
        overlap = width - period
        result = source.crop((0, 0, period, height))
        t = [(x + 0.5) / overlap for x in range(overlap)]
        ramp = Image.new("L", (overlap, 1))
        ramp.putdata([round(255 * v * v * (3.0 - 2.0 * v)) for v in t])
        margin = source.crop((period, 0, width, height))
        # Make the original source reach full weight at the end of the margin.
        result.paste(margin, (0, 0), ImageChops.invert(ramp.resize((overlap, height))))
        return result

    first = blend_edge(image)
    return blend_edge(first.transpose(Image.Transpose.TRANSPOSE)).transpose(Image.Transpose.TRANSPOSE)


def wrap_filter(image, kernel, pad):
    # Filter the central tile with pixels from its periodic neighbours.
    width, height = image.size
    expanded = Image.new("L", (width + 2 * pad, height + 2 * pad))
    for y in (-height, 0, height):
        for x in (-width, 0, width):
            expanded.paste(image, (x + pad, y + pad))
    return expanded.filter(kernel).crop((pad, pad, pad + width, pad + height))


def bake_contact_film():
    source = ASSETS / "shore-film"
    with Image.open(source / "draining-sheet.png") as sheet, Image.open(source / "capillary-beads.png") as bubbles:
        sheet = wrap_study(sheet.convert("L"))
        bubbles = wrap_study(bubbles.convert("L"))

    body = wrap_filter(sheet, ImageFilter.GaussianBlur(2.0), 10)
    retention = body.point(lambda value: round(128 + 105 * math.tanh((value - 119) / 16)))
    broad = wrap_filter(sheet, ImageFilter.GaussianBlur(5), 24)
    ridge = ImageChops.subtract(sheet, broad, offset=128)
    # Soft shoulders and narrow cores retain their integrated area in the mips.
    drain = ridge.point(lambda value: round(255 * min(1, max(0, (value - 129) / 17)) ** 1.45))
    bead = wrap_filter(bubbles, ImageFilter.MaxFilter(3), 2)
    bead = bead.point(lambda value: round(255 * min(1, max(0, (value - 5) / 157)) ** 0.82))
    across = ImageChops.subtract(ImageChops.offset(body, 0, -2), ImageChops.offset(body, 0, 2), offset=128)
    slope = across.point(lambda value: round(128 + 108 * math.tanh((value - 128) / 9)))
    write_mips([retention, drain, bead, slope], "shore-film.rgba8")


def bake_shore(directory, layer):
    stamps = []
    for name in ("advancing-lip", "backwash"):
        with (
            Image.open(directory / f"{name}.png") as coverage,
            Image.open(directory / f"{name}-life.png") as life,
        ):
            if life.mode != "L" or coverage.mode != "L" or life.size != coverage.size:
                raise ValueError(f"{name}: expected aligned grayscale coverage and life")
            stamps.extend([coverage.copy(), ImageChops.multiply(coverage, life)])
    write_mips(stamps, f"{layer}.rgba8")


def bake(ranks, thresholds, filename):
    # From dry filaments (R) to nearly unbroken fresh film (A). Keep these
    # channels independent: a normal RGBA resizer premultiplies RGB by A.
    channels = []
    for threshold in thresholds:
        def coverage(value):
            t = min(1.0, max(0.0, (value - threshold + 4) / 8))
            return round(255 * t * t * (3 - 2 * t))

        channels.append(ranks.point(coverage))

    write_mips(channels, filename)


def write_mips(channels, filename):
    with (ASSETS / filename).open("wb") as output:
        size = SIZE
        while size:
            # Filter from the source coverage to avoid cumulative rounding.
            mip = [c.resize((size, size), Image.Resampling.BOX) for c in channels]
            output.write(Image.merge("RGBA", mip).tobytes())
            size //= 2


if __name__ == "__main__":
    main()
