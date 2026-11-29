# Hull waterline replay

Compare the v34 and v35 source kits. This test runs the actual Rust collectors at 60 Hz and both kits’ WGSL through WebGPU. It reuses the six-metre, ten-station test mesh, course, controlled lighting, ocean Fourier spectrum and cameras from the v34 developer replay. The candidate's section callback intersects the complete displayed fixture mesh with the viewer's two-sided triangle test. The in-world mesh cache, its spatial hierarchy, Windows GPU and LittleBee are outside this fixture.

From the v35 source directory, with Rust/Cargo, FFmpeg, a current Vulkan or other WebGPU adapter, Python 3.11+, NumPy, Pillow and wgpu 0.33.0 installed:

```sh
python scripts/wake-attachment-replay/compare.py --baseline /path/to/v34/source --work replay-work --output verification
```

The comparison saves a matched H.264 movie, PNG and JSON. The movie plays the same 3.13 seconds in real time twice, from opposite flanks. The developer replay has an idealized sky and no background whitecaps. The image and movie use unmodified color readback. The graph reports signed lateral separation from the displayed hull at each sheet origin.

For each side at 47 consecutive poses, a compute readback evaluates the production sheet root at 41 stations. The scoring excludes the three stations used to fit the root. A separate triangle intersection locates the visible hull edge at the actual GPU root height, including the simulated broad wave and local wake displacement. Sample pairs on a suppressed dry half-sheet are counted separately from wet pairs. This tests both attachment error and the mesh fit's eligibility across time. The checks include a stopped-boat control, fallback with all mesh queries unavailable, equivalence of native pressure-wave events across versions, and identical pose, roll and Fourier inputs. The old kit and new kit are both required. No grid login or private boat mesh is used.
