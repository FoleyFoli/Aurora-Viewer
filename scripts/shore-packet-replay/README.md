# Native shoreline replay

From the v44 source directory, supply a separate, extracted v43 kit and a new output directory. Python 3, NumPy, Pillow, FFmpeg and the Rust/Vulkan viewer build dependencies are required. This offline renderer test creates four independent 10-second GPU recordings.

```
python scripts/shore-packet-replay/capture.py ../Aurora-Water-v43 ./plate-v44
```

The movie spends its first ten seconds at ordinary strength (macro 1.0, micro 0.65) and its next ten at calm strength (0.45, 0.60). Both columns restart from the same wave clock at each change of strength. Shore foam is disabled in every run. The upper camera uses Aurora's actual displaced FFT mesh, terrain shader on the rock, sand material, and water/refraction composition with a simplified test reflection. The lower view compares the millimetre-quantized surface against its known 1:16 bed. It covers a fixed six-sided rock and barely exposed ground in a twelve-metre square. These views isolate the local wet/dry transition.

The raw camera captures are display-encoded once from linear GPU output. The assembly step crops and resizes the same field of view on both versions. Each result includes the map and shader checksums, the time-averaged spread between leading and trailing shoreline sections, and the RMS inland reach measured relative to the still-water line. Calm frames also provide a one-pixel wet-edge sample. It compares the final linear water colour with the opaque colour underneath it at the same pixel. Four-neighbour ownership defines the edge, and metric bounds exclude the rock, view perimeter and sky. The JSON gives pooled median, p95 and sample counts for both versions. For a separate full-application scene with an actual unmarked decoded opaque cliff, use `Test-Shore-Lap.cmd cliff` in the kit root.
