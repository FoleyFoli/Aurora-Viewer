# Reproduce the v33 and v34 hull-contact replay

Run from the Aurora source root. The exporter needs Rust with Cargo, Python 3.11 or newer, FFmpeg on PATH, and a WebGPU adapter. For Linux, a Vulkan driver such as Mesa llvmpipe works headless. The first Rust build needs the same glam version pinned by the export fixture.

```sh
python -m pip install wgpu==0.33.0 numpy Pillow
python scripts/wake-contact-replay/compare.py --output hull-contact-captures
```

The output directory contains the H.264 movie, comparison PNG and diagnostic JSON. Use `--work PATH` to choose a different location for temporary captures and Rust build artifacts. This is a developer replay. The package also has a Windows viewer recorder for testing Aurora's full scene.

## Inputs and rendering

Both archived and new Rust collectors receive the same ten-station, six-metre test hull, the viewer's 60 Hz time-stepped course and the prescribed roll through its turns. The test hull rides the local tangent to the broad ocean swell. The collector's water query samples the strongest 384 native broad-wave coefficients, using the fixture’s known deep-water gain and the same tangent frame. Captured droplet launch heights are converted back to a frozen world-space height. Both collector exports must agree byte for byte on the original pressure-wave inputs at every one of 421 poses per speed, all roll samples, and the three-band FFT spectrum.

The shared renderer runs the shipped GPU Fourier evolution, inverse transforms and spectral mip construction. The v33 panel uses the archived wake and optics sources in `baseline-v33`. The v34 panel uses the current production sources. Both receive the same spectrum, phase, sun, sky radiance, camera, hull and depth test. The new geometry and material use the production WGSL within the hull-contact geometry markers in `env.wgsl`. The pool feeds live contacts to the sheet and committed landing intervals to ballistic spray. Medium settings give six instances per event and a 256 × 256 vessel field over 160 m. Low grazing light is 5° above the horizon and daylight is 51°.

The replay has a uniform deep bed, a controlled analytical sky, an unshadowed sun, and a parameterized motorboat. Its surface pass isolates vessel foam from background crest foam. It does not load a user's region, linked boat or EEP, or measure performance on a Windows GPU.

## Captures

Each movie chapter plays the course at real time. The first compares the 7 mph straight in daylight, and the second compares the 21 mph heeled turn at low sun. The third follows from the stern quarter with only v34 surface aeration on the left and the sheet and spray enabled on the right. The last holds the sheet and water material fixed and switches the droplets off and on as the boat slows.

The JSON includes raw linear-light contributions from the reflected environment, sun glint, submerged water and top film. Shoulder measurements use matching visible water pixels in both versions. First select the brightest 15% of archived v33 pixels in a declared band outside the side of the boat. Then measure those same pixels under v34. The JSON also counts displayed sRGB pixel changes when individual geometry stages are switched on. Daylight, low sun, a stationary boat after its deposited air has dissipated and a more distant off-hull control are included. These are sampled local measurements and should not be treated as the brightness of the entire wake.
