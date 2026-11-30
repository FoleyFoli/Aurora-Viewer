# Scene Builder 27

Build 27 continues the corrected Arrange 26 Windows source kit on Aurora `455492caf`. The name shown in the Build floater is **Scene Builder**. Existing regional drafts, asset packs and settings keep their storage identifiers.

**Windows build.** Extract the kit, run **Build Release.cmd**, and open `Viewer-27-Release\aurora-viewer.exe`. **About** ends in `scene-builder.27`. From a Git checkout, the [same launchers](../tools/arrange-windows/README.md) are in `tools/arrange-windows`.

## Editing controls

| Action | Expected result |
| --- | --- |
| Open Place or start a new Line | Scene Surface prefers stable ground by default. Brush already used this default. A saved line retains its surface choice. Turn the option off to place against a thin ledge or wall. |
| Rotate a Place preview to 37° and stamp three objects | Each new preview starts at the manual heading. The numeric field and Ctrl-drag operate on the same heading. Random rotation draws a fresh per-copy angle. Turning it off restores the manual heading. |
| Click the eye immediately left of the eyedropper | The original filled-eye and crossed-eye artwork switches with highlight visibility. Both controls use the same button style and dimensions. An eye click leaves the eyedropper unarmed. |
| Left-drag a selected object or group and release on valid support | The move ends at release and the selection stays active. Moving the mouse again requires a new drag. Releasing over a panel or invalid support ends the ordinary drag and preserves the starting pose. Explicit **Move selection** retains click-to-drop. |
| Select an already-live movable object in a draft session and drag it | A valid release applies a permission-checked live transform. Verify the root and children stay together. Repeat with two selected roots and test Undo and Redo. |
| Open Line | Straight, Curve, Complex Curve and Continuous appear above Offset. Switching away and back restores the preferred new-line shape. |
| With **Snap to lines** enabled, start a new line on a visible snap marker | The first click pins a new line to that position. Endpoints take priority over interior joints, then the path itself. Try the end of the line just finished. Click the body of an offset member away from a snap marker to reopen its line. Explicitly opened control handles remain editable. |

## Preview caching

The Build 26 queue held a cold pack member until its temporary world object disappeared. Build 27 allows up to three temporary samples in total, including samples awaiting removal. It waits for an unambiguous identity before sending the next rez and checks measured land impact and parcel headroom before overlapping work. The browser can show several active originals. Make Live takes priority over background sampling.

Test a cold pack with at least four distinct objects on buildable land. Record time to the selected object's usable preview, time until the pack is ready, and time until all temporary world copies disappear. Repeat with the warmed pack. Try cancellation while multiple samples are active and verify that only the temporary copies disappear. The linkset membership quiet period overlaps mesh and texture loading, so their individual waits cannot simply be added.

## Make Live

The publisher can keep up to two identified, pose-verified placements waiting for final land-impact confirmation while it starts the next eligible placement. A mixed batch can overlap when source identity, original-size cost, parcel and pool capacity are established. Unknown cost, resizing and limited headroom can keep a batch serial. An uncertain submission stays in the regional journal for review. New sends stop on failure while already submitted copies continue reconciling.

On the same parcel with the same settings, compare one manual inventory drop, one Make Live placement, a row of 20 copies of the same object and a batch alternating two measured originals. Record click to first visible object, first to last visible object and time to the last confirmation. Check the final object count, positions, rotations, sizes, and pending markers. Repeat near the parcel limit and with random scaling to exercise the conservative path.

## Capturing timings on Windows

After building the Release profile, run **Trace Scene Builder.cmd** in the kit. It starts the optimized viewer and enables timing for this session. The equivalent PowerShell commands are below.

```powershell
$env:RUST_LOG = 'info,aurora_viewer::build::object_placer::prepare=debug,aurora_viewer::build::object_placer::publish=debug,aurora_viewer::scene::arrange_preview=debug'
& '.\Viewer-27-Release\aurora-viewer.exe'
```

Look for `Scene Builder preview`, `Scene Builder cache capture`, `Scene Builder cache cleanup`, `Scene Builder publish` and `Scene Builder Make Live` in the viewer's session log. The cache trace reports queueing, identity, appearance and removal. The publication trace identifies inventory versus duplicate, parcel and capacity waits, first world update, identity, final pose and land impact. Preflight is the time spent before sending. First update, identity, pose and LI are elapsed times from the same send. Identity and cost can arrive in different orders.

The viewer writes one `aurora-<pid>.log` per process under `%LOCALAPPDATA%\Aurora\AuroraViewer\data\logs`. The build transcript is under `build-logs`.

| Timing record | Interpretation |
| --- | --- |
| Queue and parcel/preflight | Time before a source could be sent, including earlier pack work or a wait for parcel information. |
| First candidate and verified identity | Distinguishes the first object update from confirmation that it belongs to the requested original. |
| Cache capture | Reports the first outstanding requirement observed at each retry, such as linked parts, high-detail geometry, materials or base textures. The local capture-work field accumulates elapsed time inside capture attempts. |
| Cache cleanup | Time from the removal request until the viewer observed the identified temporary object disappear. Other eligible samples can progress during that wait. |
| Publish and Make Live | Identifies inventory rez or a verified duplicate, source lookup, local support checks, submission, first update, pose and LI. The batch total runs to the last confirmed placement. |


## Verification for this kit

| Checked | Result |
| --- | --- |
| Production viewer source | Built on Linux x64 with the pinned Rust 1.100.0 compiler and the workspace CI profile. The executable reported `0.9.14-beta.20261128.2+10.g455492caf.scene-builder.27` with `--version`. |
| Editing and simulator behavior | 977 tests passed for Build tools, Scene Builder, placement, and preview. Coverage included the two toolbar hit targets, line snaps, rotation, drag release, concurrent caching, parcel limits, cancellation and mixed Make Live batches. The memory-limited test runner compiled a separate copy with unrelated viewer test registrations excluded. The release contains the complete test sources. |
| Versioning, localization and software painter | 48 additional tests passed. |
| Windows launcher | PowerShell syntax, command and type checks passed against the Windows PowerShell 5.1 compatibility profile. The launcher accepted the kit checksum, reused a verified extraction, and rejected a bad checksum and the wrong release marker in fixture runs. |
| Native Windows and live region | Pending on Windows x64. Use the timing launcher to measure first preview, pack completion, first live copy, final confirmation and temporary-copy cleanup on your own parcel. |
