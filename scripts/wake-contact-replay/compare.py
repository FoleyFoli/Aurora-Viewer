"""Record matched hull-contact passes from the unmodified v33/v34 production functions."""

import argparse
import os
import subprocess
import sys
from pathlib import Path

from inputs import export

HERE = Path(__file__).resolve().parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument(
    "--source", type=Path, default=HERE.parents[1], help="Aurora source tree"
)
parser.add_argument("--output", type=Path, required=True, help="Output directory")
parser.add_argument("--work", type=Path, help="Optional intermediate directory")
args = parser.parse_args()
src = args.source.resolve()
out = args.output.resolve()
work = (args.work or out / "replay-work").resolve()
out.mkdir(parents=True, exist_ok=True)
work.mkdir(parents=True, exist_ok=True)
export(src, work)
env = os.environ | dict(
    WATER_REPLAY_SOURCE=str(src),
    WATER_REPLAY_WORK=str(work),
    WATER_REPLAY_BASE=str(HERE / "baseline-v33"),
    WATER_REPLAY_OUT=str(out),
)
env.pop("WATER_REPLAY_OPTICS", None)
subprocess.run([sys.executable, str(HERE / "record.py")], env=env, check=True)
