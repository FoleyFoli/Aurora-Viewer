"""Capture v42/v43 on Aurora's native GPU renderer and assemble the matched comparison."""
import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import sys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('v42', type=Path, help='v42 kit or its source directory')
    parser.add_argument('output', type=Path, help='directory for raw frames and finished comparison')
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    candidate = here.parents[1]
    previous = args.v42.resolve()
    if not (previous / 'Cargo.toml').is_file():
        previous = previous / 'source'
    output = args.output.resolve()
    raw = output / 'captures'
    shader_path = Path('crates/aurora-render/src/shaders')
    for version, source in [('v42', previous), ('v43', candidate)]:
        shaders = source / shader_path
        if not (shaders / 'shoreward_wave.wgsl').is_file():
            parser.error(f'Missing Aurora shaders in {shaders}')
        for foam in (0, 1):
            capture = raw / f'{version}-{foam}'
            capture.mkdir(parents=True, exist_ok=True)
            env = os.environ.copy()
            env.update({
                'AURORA_SHORE_CORNER': '1',
                'AURORA_SHORE_REPLAY_GRADE': '0.0625',
                'AURORA_SHORE_REPLAY_FOAM': str(foam),
                'AURORA_SHORE_REPLAY_MOVIE': '1',
                'AURORA_SHORE_REPLAY_SHADERS': str(shaders),
                'AURORA_SHORE_TEST_FRAMES': str(capture),
                'AURORA_SHORE_REPLAY_HAZE': '0',
                'AURORA_SHORE_REPLAY_SURVEY': '1',
                'AURORA_SHORE_REPLAY_AIR': '0',
                'AURORA_SHORE_REPLAY_CLOSE': '0',
            })
            inputs = []
            for name in ('common','water_spectrum','ocean_distant','shoreward_wave','object','env'):
                path = shaders / f'{name}.wgsl'
                inputs.append(f'{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}')
            (capture / 'inputs.txt').write_text('\n'.join(inputs) + '\n')
            subprocess.run([
                'cargo', 'test', '--locked', '-p', 'aurora-render', '--lib',
                'shore_contact_receiver_color_replay', '--', '--ignored', '--nocapture',
            ], cwd=candidate, env=env, check=True)
    subprocess.run([
        sys.executable, str(here / 'compare.py'), str(raw / 'v42-0'), str(raw / 'v43-0'),
        str(output), '--before-foam', str(raw / 'v42-1'), '--after-foam', str(raw / 'v43-1'),
    ], check=True)


if __name__ == '__main__':
    main()
