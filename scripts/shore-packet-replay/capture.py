"""Render v43 and v44 on the same native Aurora GPU replay and assemble the result."""
import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import sys

SHADERS = ("common", "water_spectrum", "ocean_distant", "shoreward_wave", "object", "env")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("v43", type=Path, help="extracted v43 kit or its source directory")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    candidate = here.parents[1]
    previous = args.v43.resolve()
    if not (previous / "Cargo.toml").is_file():
        previous = previous / "source"
    output = args.output.resolve()
    captures = output / "captures"
    for version, source in (("v43", previous), ("v44", candidate)):
        shaders = source / "crates/aurora-render/src/shaders"
        if not (shaders / "shoreward_wave.wgsl").is_file():
            parser.error(f"Missing shoreline shader in {shaders}")
        for mode in ("ordinary", "calm"):
            dest = captures / f"{version}-{mode}"
            dest.mkdir(parents=True, exist_ok=True)
            env = {
                **os.environ, "AURORA_SHORE_CORNER": "1", "AURORA_SHORE_REPLAY_CALM": str(int(mode == "calm")),
                "AURORA_SHORE_REPLAY_GRADE": "0.0625", "AURORA_SHORE_REPLAY_FOAM": "0",
                "AURORA_SHORE_REPLAY_MOVIE": "1", "AURORA_SHORE_TEST_FRAMES": str(dest),
                "AURORA_SHORE_REPLAY_SHADERS": str(shaders), "AURORA_SHORE_REPLAY_HAZE": "0",
                "AURORA_SHORE_REPLAY_SURVEY": "1", "AURORA_SHORE_REPLAY_AIR": "0", "AURORA_SHORE_REPLAY_CLOSE": "0",
            }
            hashes = [(shaders / s).with_suffix(".wgsl") for s in SHADERS]
            (dest / "input.txt").write_text("".join(f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.name}\n" for p in hashes))
            subprocess.run(["cargo", "test", "--locked", "-p", "aurora-render", "--lib",
                            "shore_contact_receiver_color_replay", "--", "--ignored", "--nocapture"],
                           cwd=candidate, env=env, check=True)
    subprocess.run([sys.executable, str(here / "compare.py"), str(captures), str(output)], check=True)


if __name__ == "__main__":
    main()
