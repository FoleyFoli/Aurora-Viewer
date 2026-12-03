# Scene Builder 29

Build 29 continues the Scene Builder fork on Aurora `455492caf`. Extract the Windows kit, run **Build Release.cmd**, and launch **Trace Scene Builder.cmd** to use the optimized viewer with session timings. The executable is `Viewer-29-Release\aurora-viewer.exe`. The fork version ends in `scene-builder.29`.

## Preparing a pack

Scene Builder now keeps up to three previously identified world copies loading independently. A slow appearance on one of these copies can overlap preparation of other pack members. Temporary samples still share a separate three-sample limit that includes copies awaiting removal. Only one newly rezzed temporary object waits for its identity at a time. Fresh LI and parcel capacity determine whether another eligible sample can start.

An object-cache announcement from the simulator can carry the only flag identifying a newly created object. If Aurora requests full details, it now keeps the original announcement time and matches it once to the same simulator, local object ID and CRC. A conflicting revision, deletion, expired announcement or closed circuit discards that evidence. Scene Builder still verifies the owner, source, position and unique world object before adopting a copy. This handles one sequence that could produce Build 28’s timeout. A missing or ambiguous reply can still leave an item unconfirmed.

Hover a pack row for its current stage. The bug icon opens **Scene Builder debug history** in the Release build as well. The row and named cache events distinguish waiting for parcel capacity, sending a rez, identifying its world object, loading its appearance and removing a temporary copy. A recoverable appearance or preflight failure can retry twice. After an ambiguous rez, Scene Builder watches for a late reply and avoids creating another physical copy. An exhausted or unresolved row shows its reason.

The [Build 28 object measurements](SCENE_BUILDER_28.md#returning-to-a-pack) remain local to the same account and grid. The new network evidence lasts only in memory.

## Make Live and Clear draft

Queued publication takes priority over new pack warming. Previously submitted sample requests are still reconciled. Within a new batch, ready entries can go first when another scaled entry lacks its original dimensions. Make Live can request a measurement for that source, including when its row is not selected. Size, modification permissions, source eligibility, and live parcel capacity still apply. A resized entry that cannot obtain its measurement stays in the draft.

The progress line gives the source name, current stage, number sent and number confirmed. After a send, the viewer allows up to 15 seconds to identify the world object. Verifying its identity gives it up to 15 seconds to confirm its transform. The first confirmed transform gives accounting up to 30 seconds. The viewer records the verified world UUID in the regional draft journal. If publication becomes uncertain, the review entry can show that UUID after reopening the viewer. A missing final confirmation never automatically sends a second copy. Build 29 reads earlier journals. Once Build 29 records a verified UUID, use Build 29 or later to reopen that regional draft.

**Clear draft** removes unsent local placements and reports how many it cleared and how many are unconfirmed. Unconfirmed positions appear as orange rings when a publication job is no longer tracking them. Open the review control beside Make Live to inspect those locations. Compare the marker and any recorded world UUID with the object on the parcel before deciding whether to return a placement to the draft. The source’s green inventory indicator denotes a prepared appearance available for reuse.

## Floater layout

| Section | Contents | Initial state |
| --- | --- | --- |
| Object options | Preview sampling on terrain, source randomization, subfolder inclusion, and land-impact filters where applicable | Closed |
| Placement | Surface and orientation rules supported by the current mode, including stable ground and Brush crowding | Closed |
| Transform | Offset, rotation, scale, randomization, and per-axis controls | Open |

The viewer saves expansion choices across modes and restarts. Line shape and Brush size, spacing, and density are accessible with the settings folded. The active source, progress and draft actions stay outside the three sections.

## Checking the result on a region

Use the [Windows walkthrough](SCENE_BUILDER_33_WALKTHROUGH.md) with the same cold pack and parcel as Build 28. Time the first usable appearance, the last pack member, and the last sample removal separately. For Make Live, record the click, first visible world object, last visible object, and final confirmation. Inspect the resulting world-object count and the positions left after Clear draft. The detailed session log is in `%LOCALAPPDATA%\Aurora\AuroraViewer\data\logs\aurora-<pid>.log`.

## Offline verification

The packet regression sends a simulator cache announcement with the creation flag followed by full or compressed object details without the flag. Both cases preserve the original announcement time. The publication regression holds LI for 21 seconds and confirms the UUID from the first request. A mixed-batch regression verifies two final copies and deletion of the one temporary measurement sample. Other cases exercise a linked object's appearance while a sibling starts, two existing roots loading together, panel reopening after an ambiguous rez, and Clear followed by a journal restart.

The Windows launcher checks the source SHA-256, fork version, x64 executable and stack reserve. Launcher preflight, source extraction, Windows PowerShell 5.1 compatibility checks and a Linux viewer build were exercised for this release. Native Windows compilation and timing on a Second Life parcel are part of the walkthrough above.
