# FFT dock contact replay

These five numeric CSVs are ready to feed to the v47 GPU fixture. Each row has twelve floats in the order used by `WaterEvent`: world X, Y and Z, birth time in seconds, the four motion fields, and the four effect parameters. The third parameter is the regional water datum. The second parameter selects the event kind. The last parameter depends on that kind. Files have no header.

| File | Source and placement |
| --- | --- |
| `post.csv` | A 0.32 m wide support at (117.01, 172.65). The production piling collector samples the moving FFT water and receives two confirmed section half-widths of 0.16 m. The records drive its two-sided surface disturbance in the dock view. |
| `feet.csv` | Alternating left and right footfalls and their associated wakes from the viewer's animated-volume collector. The first strike is placed at (117.32, 172.39). The records include the motion of both feet over three seconds. |
| `hand.csv` | A hand sweeps through the surface while the root stays still. The first strike is placed at the same point as the foot replay. |
| `fast.csv` | A 4.4 × 1.8 × 1.25 m box pitched 12° nose down. After 0.3 s, its root drops at 6 m/s and moves forward at 1.56 m/s. The initial root is (120, 172.4, 21.42). |
| `slow.csv` | The same pose and projected path, with a 0.32 m/s descent. Both vehicle cases query the displaced ocean at their recorded world coordinates. |

The renderer draws a post and raised deck over a 2.5 m deep bed. The vehicle cases also draw the pitched body. The foot and hand cases isolate their water response with a synthetic pose sequence. They do not draw a skinned avatar. The linked demo vehicle in `Test-Dock-Contact.cmd` has a cab and four wheels and follows its own approach.

## Render a matched pair

Run the following in PowerShell from the kit's `source` directory. Set `$caseName` to `post`, `feet`, `hand`, `fast` or `slow` before running. The two output folders contain matching camera and wave phases. Only the supplied contact events differ.

```powershell
$caseName = 'fast'
$env:AURORA_DOCK_EVENTS = (Resolve-Path ".\scripts\dock-contact-replay\$caseName.csv").Path
$env:AURORA_WATER_SEAM_GRID = '0.5'
$env:AURORA_WATER_SEAM_EEP = '1'
$env:AURORA_SHORE_REPLAY_FOAM = '0'
Remove-Item Env:AURORA_DOCK_ENTRY_SPEED -ErrorAction SilentlyContinue
Remove-Item Env:AURORA_DOCK_PARTICLES -ErrorAction SilentlyContinue
if ($caseName -in @('fast','slow')) {
    $env:AURORA_DOCK_ENTRY_SPEED = if ($caseName -eq 'fast') { '6.0' } else { '0.32' }
    $env:AURORA_DOCK_PARTICLES = '1'
}
foreach ($reference in @('0','1')) {
    $env:AURORA_DOCK_CONTROL = $reference
    $env:AURORA_SHORE_TEST_FRAMES = Join-Path $env:TEMP "Aurora-Water-v47-$caseName-$reference"
    New-Item -ItemType Directory -Force $env:AURORA_SHORE_TEST_FRAMES | Out-Null
    cargo test --locked -p aurora-render --lib shore_contact_receiver_color_replay -- --ignored --nocapture --test-threads=1
    if ($LASTEXITCODE) { throw "Dock replay failed ($LASTEXITCODE)" }
}
```

Case 0 uses the recorded events. Case 1 omits them. Each 384 × 240 `frame-*.rgba32f` contains three consecutive little-endian float RGBA images: the final linear surface color, water world coordinates with a coverage channel, and the opaque reference. The test draws 24 frames at 15 samples per second with an initial frame before first contact. Each pair needs about 203 MiB of free space.

## Regenerate the moving-object and body records

From the same `source` directory, run the native viewer producer tests:

```powershell
$eventPath = Join-Path $env:TEMP 'Aurora-Water-v47-events'
$env:AURORA_RIGID_REPLAY = $eventPath
$env:AURORA_BODY_REPLAY = $eventPath
cargo test --locked -p aurora-viewer export_rigid_entry_replay -- --ignored --nocapture
cargo test --locked -p aurora-viewer export_dock_body_events -- --ignored --nocapture
```

The rigid exporter writes `fast-world.csv` and `slow-world.csv` for the dock camera plus flat-water control files in local coordinates. The packaged vehicle inputs contain the world-space records. The body exporter writes `feet.csv` and `hand.csv` in local coordinates. For each body stream, move the first strike or dive (kind 8 or 6) to (117.32, 172.39) by adding the same XY offset to every row. Keep Z, time, motion and event parameters intact. The body replay's fixed water surface and the dock view's moving FFT water are deliberately separate controls. `Test-Images/Rigid-Entry-v47.json` records the producer settings and fingerprints before this staging step.
