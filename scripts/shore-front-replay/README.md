# Traveling lap comparison

From the v43 kit, run this command with the unmodified v42 kit available. The command works in PowerShell and Bash. It uses the Rust toolchain and system dependencies required to build Aurora, Python with NumPy and Pillow, and FFmpeg on PATH.

```sh
python source/scripts/shore-front-replay/capture.py <path-to-v42-kit> <output-directory>
```

The script renders four 120-frame sequences with the same v43 test harness, then generates `Traveling-Lap-v43.mp4`, a still, and a JSON file. The two versions select the shader files from their own kit. Each raw capture occupies approximately 37 MiB. To rebuild the comparison from existing captures, run the following from this directory.

```sh
python compare.py captures/v42-0 captures/v43-0 . --before-foam captures/v42-1 --after-foam captures/v43-1
```

## What the comparison measures

Both cameras look at a grounded six-sided opaque rock on a planar 1:16 bank centred at (128, 180, 20). The GPU runs Aurora's shared FFT and shoreline displacement, actual water mask, depth-tested opaque terrain and water color passes, and reflection/refraction composition. The coarse survey is rebuilt from the known bed. v43 also builds its fine corner atlas from the same rock footprint. The bed and opaque fixture rock use the production fs_terrain entry point, including its wet-receiver path. The live viewer uses the decoded object mesh and object material pipeline. The fixture uses controlled lighting, a fixed camera and a sand pattern to make the bed visible. Macro amplitude is 1 and micro amplitude is 0.65. Both revisions receive the same frame time at 12 Hz, starting at zero.

The first five seconds disable shore foam. The second five enable the shipping shore-foam art and shader without interrupting the clock. The separate history surface for accumulated open-ocean and vessel foam contains zeroes. Reflection includes the opaque rock with a fixed shaded material. This controlled renderer fixture isolates the shoreline in a small, known scene. Live-grid streaming, alpha-blended faces and personal environment overrides fall outside its coverage.

The overhead view is a second projection of the same production-displaced water mesh. The test writes its surface height on a 12 m square grid at 9.375 cm spacing with 1 mm height quantization. Postprocessing compares height to the bed, excludes the solid rock footprint, and traces the transition between wet and dry. The dashed line is mean water height intersecting the ground. The raw `height-*.i16` values are signed little-endian millimetres above mean water. The raw `shore-*.ppm` files contain the synchronized unannotated camera view.

The JSON preserves gauge time series for the exposed approach, side and lee, four open-bank transects, and the maximum and RMS change in inland water reach. Crest timing is computed from local surface maxima independently of pixel color. The still uses the fixed frame with the largest projected ownership change. The MP4 contains the complete 10 seconds.
