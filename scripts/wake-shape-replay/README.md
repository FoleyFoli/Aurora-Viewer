# Reproduce the v32 and v33 boat wake comparison

From the extracted Windows source kit, or a Linux checkout with the same directory structure, run the following with Python 3.11+, Rust/Cargo (2024 edition), FFmpeg on PATH, and a Vulkan adapter. The comparison shipped in this kit was rendered with wgpu-py 0.33 and Mesa llvmpipe on Linux.

```sh
python -m pip install wgpu==0.33.0 numpy Pillow
python source/scripts/wake-shape-replay/compare.py --source source --output wake-shape-results
```

The driver exports Aurora's three FFT bands, the native 7 and 21 mph test courses, and the swept hull events at 60 Hz with Cargo. The first run needs access to the pinned glam dependency. On Linux the default font is Liberation Sans. Windows uses Arial. Set WATER_FONT and WATER_FONT_BOLD to select other TrueType fonts. Both the baseline and the exporter are included in the adjacent wake-material-replay directory.

The output directory contains a 15 fps H.264 comparison and a lossless PNG. The replay-work subdirectory contains the emitted inputs, assembled shaders and replay-results.json. That JSON includes the adapter, SHA-256 of the shared and independent inputs, chapter bounds, signed straight-line height measurements and regression results.

## What the views show

Each column rasterizes the corresponding production water_wake.wgsl into an independent half-float wake atlas, then uses that atlas for both displacement and shading. v32 uses the archived emitter shader shared by v31 and v32. Its byte identity with the original v32 source was verified when preparing this release. The v32 and v33 optical and FFT shader hashes must match for this fixture. The additional heading-up view samples the height channels directly with bilinear interpolation. Its scale is fixed across both versions and every frame. The displayed ±15 cm limits only saturate the diagnostic colors. The hull outline on the chart marks the dimensions of the test source.

The first chapter isolates the hull waves. The second follows their displacement in metres as the boat turns. Three chapters cover grazing sunset and foam on the fast course, then the last follows the 7 mph course into its turn. The boat model is simplified, the bed is uniformly deep, and the sky is controlled. Actual region geometry, EEP, SSR, reflection probes and viewer post-processing are exercised by the kit's native Windows recording tools.

## Interpreting the measurements

The straight-line check examines both sides of the 21 mph course, 4–14 m behind the hull center at native frames 63, 66 and 69 (15 fps). On each side it examines 825 candidate straight lines with outward slopes 0.05–0.45 and centerline intercepts −1 to +2 m. Samples falling within 0.65 m of the centerline are excluded. At 0.25 m axial intervals, it measures the longest uninterrupted **axial** span of positive and negative hull displacement at each magnitude threshold (2, 3, 4 or 5 cm). The 10 m search window limits the maximum reportable span. This measures the continuity of both raised shoulders and troughs. To track the overall disturbance, the report also gives the minimum and maximum heights, RMS height and RMS slope from atlas texels in a fixed 16 m wide strip, 4–14 m aft of the hull center. The underlying FFT sea is excluded from this diagnostic. For this recorded course the fixture checks that the v32 crests and troughs reach at least 9 m at the 3 cm threshold, the v33 spans stay within 6 m, and the revised strip retains at least 65% of the v32 RMS height.

With the wake disabled and after it clears, the two RGB buffers must match exactly in both lighting conditions. With the wake active, the two foam deposition channels must match exactly and heights must differ on the 7 mph straight, 21 mph straight and 21 mph turn. A union of the two wake footprints, expanded by two image pixels for the neighboring finite-difference sample, defines the excluded area for the outside-wake check. All RGB pixels outside it must match.
