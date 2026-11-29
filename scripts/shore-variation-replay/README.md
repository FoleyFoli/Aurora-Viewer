# Shore variation replay

Render the v40 and v41 shoreline foam assets through their respective production WGSL sampling functions. Supply two unpacked Aurora water source trees and a WebGPU graphics adapter. The reference run used wgpu-py 0.31.1 and Mesa llvmpipe Vulkan. The MP4 encoder requires FFmpeg on PATH. The metrics run needs only wgpu-py and NumPy. PNG and MP4 also use Pillow 10.1 or newer.

Run from a checkout's root, replacing the first two arguments with the paths to the baseline and current source trees. Each source path should contain `assets` and `crates`.

```sh
python -m pip install wgpu==0.31.1 numpy "Pillow>=10.1"
python scripts/shore-variation-replay/measure.py ../v40/source . results.json
python scripts/shore-variation-replay/render.py ../v40/source . comparison.png
python scripts/shore-variation-replay/render.py ../v40/source . comparison.mp4
```

The numeric recurrence thresholds use the **v40** source as baseline. Later kits with the four v41 shoreline motifs can serve as the candidate. Display labels come from the two kits’ README files. Each run records the hashes of the supplied shaders and packed assets.

The historical fixture measures the advancing foam, backwash and deposited white strands only. Its stage supplies simplified lighting and terrain color. The v42 thin-sheet transmission, changing wet sheen and handling of opaque walls require the full water/terrain composite. When supplied with v42 inputs the loader binds the additional film texture along with the six earlier layers.

The strip holds film age, width and cross-shore coordinate constant. It uses the four production shore harmonics and the viewer's signed, 4096-second shared clock. Rendered peaks are sampled across a 64 m straight bank at the first 12 prominent local crests measured at 8 Hz, beginning at t=4 s. The JSON records shape correlation when shifted by the old 2 m tile distance, coverage overlap across successive crests, normalized Fourier amplitude at the old spacing, camera motion, region rebases and per-frame changes through the clock seams.

The uniform overhead view integrates 62 times across the full 64 m bank and 4 m cross-shore width. It applies the production lip, return and terrain-residue weights. Its finite range and camera geometry differ from a perspective view. Eight additional perspective cameras show how the density varies by location. The PNG and movie use the same camera on both versions, a planar 12.5% grade and shelter 175/255.

The stage supplies the survey and bank intersection, neutral lighting and fixed water color. There is no grid connection, avatar, dynamic foam-history map, full ocean shading or reflection capture. Shader validation and full viewer testing are separate. Re-run the included measurements after changes to the production sample functions. If the production call sites change, update the staged inputs in `gpu.py` and `stage.wgsl`. The metric driver exits with a nonzero status on recurrence, coverage, expiration or camera-registration regressions and writes the numeric results before exiting.
