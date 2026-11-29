"""Build both real Rust collectors and prove the matched inputs are bit-identical."""

import os
import re
import subprocess
import sys
from pathlib import Path

import numpy as np

here = Path(__file__).resolve().parent


def export(source, work):
    common = here.parent / "wake-material-replay" / "export-inputs.py"
    baseline = work / "archive-inputs"
    baseline.mkdir(parents=True, exist_ok=True)
    course = (here / "course.rs").read_text()
    historic = baseline / "course.rs"
    historic.write_text(
        re.sub(r"// BEGIN CANDIDATE.*?// END CANDIDATE", "", course, flags=re.S)
    )
    for dest, hulls, tail in [
        (baseline, here / "baseline-v33" / "water_hulls.rs", historic),
        (
            work,
            source / "crates/aurora-viewer/src/scene/water_hulls.rs",
            here / "course.rs",
        ),
    ]:
        env = os.environ | {
            "WATER_REPLAY_COURSE": str(tail),
            "WATER_REPLAY_HULLS": str(hulls),
            "WATER_REPLAY_STATIONS": str(here / "hull.csv"),
        }
        # Both small executables depend on the same pinned glam crate.
        env.setdefault("CARGO_TARGET_DIR", str(work / "rust-target"))
        subprocess.run(
            [sys.executable, str(common), str(source), str(dest)], env=env, check=True
        )
    assert (work / "spectrum.bin").read_bytes() == (
        baseline / "spectrum.bin"
    ).read_bytes()
    for mph in (7, 21):
        runs = []
        for path in (baseline, work):
            pose = np.fromfile(path / f"poses-{mph}.bin", np.float32).reshape(-1, 6)
            es = np.fromfile(path / f"events-{mph}.bin", np.float32).reshape(-1, 12)
            runs.append((pose, np.split(es, np.cumsum(pose[:, -1].astype(int)))[:-1]))
        np.testing.assert_array_equal(runs[0][0][:, :5], runs[1][0][:, :5])
        for a, b in zip(runs[0][1], runs[1][1]):
            np.testing.assert_array_equal(a, b[b[:, 9] == 9])
        assert (work / f"heel-{mph}.bin").read_bytes() == (
            baseline / f"heel-{mph}.bin"
        ).read_bytes()


if __name__ == "__main__":
    export(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve())
