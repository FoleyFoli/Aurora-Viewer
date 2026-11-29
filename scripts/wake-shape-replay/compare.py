"""Recreate the v32/v33 matched wake-shape comparison with a locally available Vulkan adapter."""

import argparse
import os
from pathlib import Path
import subprocess
import sys

here = Path(__file__).resolve().parent
shared = here.parent / "wake-material-replay"
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument(
    "--source",
    type=Path,
    required=True,
    help="Aurora source root containing Cargo.toml and crates",
)
parser.add_argument(
    "--output",
    type=Path,
    required=True,
    help="Destination for the video, still, metrics and intermediate data",
)
args = parser.parse_args()
source = args.source.resolve()
out = args.output.resolve()
work = out / "replay-work"
work.mkdir(parents=True, exist_ok=True)
if not (source / "crates/aurora-render/src/ocean.rs").is_file():
    parser.error("--source must name the Aurora source root")
env = dict(
    os.environ,
    WATER_REPLAY_SOURCE=str(source),
    WATER_REPLAY_OPTICS=str(here.parent / "wake-contact-replay" / "baseline-v33"),
    WATER_REPLAY_HULLS=str(here.parent / "wake-contact-replay" / "baseline-v33" / "water_hulls.rs"),
    WATER_REPLAY_BASE=str(shared / "baseline"),
    WATER_REPLAY_WORK=str(work),
    WATER_REPLAY_OUT=str(out),
)
env.setdefault("WGPU_BACKEND_TYPE", "Vulkan")
subprocess.run(
    [sys.executable, str(shared / "export-inputs.py"), str(source), str(work)],
    env=env,
    check=True,
)
subprocess.run([sys.executable, str(here / "record.py")], env=env, check=True)
print("Outputs:", out, "\nMetrics:", work / "replay-results.json")
