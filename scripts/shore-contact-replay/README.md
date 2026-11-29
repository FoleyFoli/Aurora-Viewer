# Native waterline color replay

The renderer test draws the real displaced FFT water mesh and its exclusion and interface depth, renders an opaque textured slope and a reflected upright post, and composites the production water shader against the same opaque buffers. A second water attachment records which pixels the rendered water actually covers. It uses single-sample reverse depth and the matched interface. Terrain survey, sky, light, post, and camera are synthetic. The viewer's UI and display postprocessing are outside this test.

From the extracted v42 `source` directory in PowerShell, run a matched view of the moving water and opaque receiver:

```powershell
$env:AURORA_SHORE_REPLAY_GRADE = '0.25'
$env:AURORA_SHORE_REPLAY_SURVEY = '1'
$env:AURORA_SHORE_REPLAY_FOAM = '0'
$env:AURORA_SHORE_TEST_FRAMES = Join-Path $PWD 'contact-v42'
cargo test --locked --profile ci -p aurora-render --lib shore_contact_receiver_color_replay -- --ignored --nocapture
```

The output has twelve frames spaced 0.6 seconds apart. Each file contains three 320 by 192 planes of little-endian RGBA32F in sequence. Plane one is the composited linear color. Plane two stores the water position relative to (256, 252, 20) in metres and a water ownership flag in alpha. Plane three is the opaque scene color the renderer supplies to refraction. The separate metric report in the kit tests maximum absolute linear RGB difference to that receiver where the gap from water to ground is at most 1 cm and where the edge advances or retreats within 3 cm. It also checks dry-air error and a reflected post.

To compare v41 in this same fixture, change the output directory and set `AURORA_SHORE_REPLAY_SHADERS` to the absolute path of v41's `source/crates/aurora-render/src/shaders`. Run the same test. Remove this environment variable to return to the candidate. The first six packed foam layers agree byte for byte between these two source kits. The v42 sampler has an additional seventh layer.

| Environment variable | Effect |
| --- | --- |
| `AURORA_SHORE_REPLAY_GRADE` | Rise divided by run. The reference cases use 0.03125, 0.25 and 1.4. |
| `AURORA_SHORE_REPLAY_SURVEY=0` | Removes wave-chart data while retaining the real opaque receiver and local bed grid. |
| `AURORA_SHORE_REPLAY_FOAM=1` | Enables the normal shoreline foam in both water and ground. Wet-ground shading is enabled in every comparison. |
| `AURORA_SHORE_REPLAY_AIR=1` | Disables water-column lighting and fog while retaining the opaque ground's material and wetness. Measure uncovered pixels below nominal level against this control. |
| `AURORA_SHORE_REPLAY_CLOSE=1` | Moves the camera to 0.95 m above nominal water, looking along the bank. Uses the same textured ochre slope in both versions. |
| `AURORA_SHORE_REPLAY_MOVIE=1` | Writes 96 color PPMs at 12 Hz with the common display transfer applied. |

For the film, set `AURORA_SHORE_REPLAY_FOAM=1`, `AURORA_SHORE_REPLAY_CLOSE=1` and `AURORA_SHORE_REPLAY_MOVIE=1`, keep the 1:4 bank, choose a new output directory, and repeat for each revision. The camera, wave clock and integration step are identical across the two draws. GPU and driver rounding can vary slightly.

Three older spike-fixture files are needed only when executing the separate reusable-ocean and water-coupling spike tests. The shoreline test builds from this kit without them.

With NumPy installed, generate per-band metrics from two numeric captures:

```powershell
python scripts/shore-contact-replay/compare.py ..\contact-v41 ..\contact-v42 report.json
```

Supply `--baseline-air` and `--candidate-air` pointing to each version's respective air-only capture to compute uncovered-ground error. Run the same paired captures with `AURORA_SHORE_REPLAY_HAZE=1` to exercise a non-classic probe-ambiance sky in the fixture.

For the v44 calm, steep shoreline comparison, set `AURORA_SHORE_CORNER=0`,
`AURORA_SHORE_REPLAY_GRADE=0.5`, `AURORA_SHORE_REPLAY_CALM=1`,
`AURORA_SHORE_REPLAY_CLOSE=1` and `AURORA_SHORE_REPLAY_SURVEY=1`. Set
`AURORA_SHORE_REPLAY_FOAM`, `AURORA_SHORE_REPLAY_MOVIE`,
`AURORA_SHORE_REPLAY_HAZE` and `AURORA_SHORE_REPLAY_AIR` to `0`.
The calm fixture uses macro amplitude 0.45 and micro amplitude 0.60.
Run the ignored test above twice with separate output directories and each
revision's shader path. With NumPy and Pillow installed, create the image and
signed linear-light measurements using the two raw capture directories.

```powershell
python scripts/shore-contact-replay/steep.py ..\steep-v43 ..\steep-v44 Calm-Steep-Bank-v44
```

To include the dry-ground fog control, repeat each steep-bank run with
`AURORA_SHORE_REPLAY_AIR=1` in fresh directories. Append
`--v43-air ..\steep-v43-air --v44-air ..\steep-v44-air` to the analysis
command. The water-ownership mask must match each ordinary capture exactly.
