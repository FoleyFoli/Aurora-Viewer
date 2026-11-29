# Reproduce the v31 and v32 wake material comparison

This offscreen regression fixture compares the two wake materials along the viewer's native 7 and 21 mph test course. The two panels of each pair use the same input FFT, wake atlas, camera and lighting. In v33 and later this historical replay renders both panels with the archived v31/v32 wake shader. Use the sibling wake-shape-replay fixture for the v32/v33 geometry comparison. It uses the package's three Fourier wave bands, including its 2 m optical band, with the shipped GPU evolution, inverse FFT and spectral mip builder. The small Rust exporter uses the existing spectrum initialization, 60 Hz hull collector and native test trajectory directly from the selected Aurora source.

The two versions' coverage, roughness, glint, submerged plume, foam BRDF and ripple deformation are extracted from their respective WGSL material sources. The scene has a uniformly deep bed, a controlled sky and six primitive parts at the demo boat dimensions. The test hull follows the local broad-wave height for waterline contact in this fixture. The chase camera and grazing camera are specific to the material test. The full viewer additionally resolves EEP, region geometry, shadows, refraction captures, SSR, probes, post-processing and display settings. To test those paths or an actual boat, use the Windows recording launchers in the package.

## Run

The development fixture requires Rust with Cargo, Python 3.11 or newer, FFmpeg, a Vulkan implementation and the Python packages below. It was exercised on Linux with wgpu-py 0.33, wgpu-native and Mesa llvmpipe. A hardware Vulkan adapter can render the same input. The font defaults are Liberation Sans on Linux and Arial on Windows. Set WATER_FONT and WATER_FONT_BOLD to override their locations.

From the extracted kit directory, substitute the actual location of replay.py if needed.

```sh
python -m pip install wgpu==0.33.0 numpy Pillow
python source/scripts/wake-material-replay/replay.py --source source --output wake-material-results
```

The first run downloads glam for the small input exporter. The destination contains the H.264 MP4, the PNG comparison and a replay-work directory. replay-results.json in that directory includes the shader hashes and pixel checks for the disabled-wake, cleared-wake and wake-enabled controls. The grazing diagnostic measures the direct-sun contribution alone by comparing a normal frame with a second frame in which only that reflected solar lobe is suppressed. It reports pixels where v32 foam coverage exceeds approximately 30% and the v31 direct glint was visible. The uncompressed captured shaders are saved alongside it. The screenshot includes the two 21 mph lighting conditions and a separate low-angle pass. The video opens with the 7 mph daylight run.

To compare a later release, point --source at that version. The baseline folder contains the v31 shaders. The offscreen material driver intentionally extracts the tested production code by explicit source boundaries and will report an error if those stages are reorganized. If a future version changes emission or FFT algorithms, capture those changes with a pair of independent pipelines before using this shared-input comparison.

The resource loader accepts historical three- and six-layer foam arrays and the seven-layer v42 array. This archived offshore wake fixture samples only the ocean and vessel channels. The v42 contact-film map is bound in its production slice for callers that reuse the replay driver.
