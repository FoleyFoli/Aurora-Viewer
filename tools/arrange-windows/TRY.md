# Try Scene Builder 35

## Build and identify

1. Extract the complete kit and run **Build Release.cmd**. Open `Viewer-35-Release\aurora-viewer.exe`. **About** should show `0.9.14+geed10a210.scene-builder.35`; Windows file/product versions should read `0.9.14.35`.
2. For the offline workshop, run **Build.cmd**, then **Offline Demo.cmd**. Existing Parcel, No Entry and Boundary workshop launchers remain available. Run **Build.cmd -Test** for the workspace tests. Never enter grid credentials in an automated test.
3. Use **Trace Scene Builder.cmd** with the Release viewer when comparing cold and warm caching. The source archive hash and exact Git commit/tree are in the kit manifest.

## Tools, shortcuts and the bottom strip

- Open Scene Builder. Click blank ground in Select: selection clears and the tool remains Select.
- Use the panel, bottom buttons and **1–4** to switch Select, Place, Line and Brush. The bottom buttons show actual keycaps. Start a line and change tools: the unfinished construction cancels, while settings remain.
- Bind a gesture to one of those digits. It must not fire when that digit switches Scene Builder tools. Type the same digits in chat, search and numeric fields; typing must work. Close Scene Builder and confirm ordinary gestures work again. Check a remapped tool shortcut too.
- Sit down, fly and enable Flycam separately. The strip should leave room for the actual avatar action panel. Resize the window and increase UI scale to check the stacked fallback. Click the strip over an object and confirm no world click or placement leaks through.
- Change assets. The single preview rotates for about three seconds. Keep it open using the small up arrow; close it with the down arrow. Choose a Brush folder or a multi-row pool: scroll through the eligible thumbnails and compare them with the actual brush sources. Random dabs must not keep resetting the three-second timer. A thumbnail alone must not cause another sample rez.

## Eyedropper and variants

- Pick a local preview, a live owned object, and a live object for which inventory has name/creator matches. A match becomes active with no chooser window. Select changes to Place; Place, Line and Brush remain active. The pick itself must never place a new copy.
- Include same-name variants with different diffuse textures, tint, UV mapping or PBR materials. Cache them normally, then pick each variant in world. A known matching appearance should win over a name-only candidate; equivalent matches prefer the active pool and other Asset Packs.
- Try an uncached ambiguous variant: any approximate result is labeled briefly. The viewer must not claim that the oldest result proves an exact original, or rez every candidate to decide.
- Pick an object absent from inventory and one whose matching original cannot be used. The compact failure feedback should differ, and the existing source/tool should remain intact. Repeat while inventory is still loading.

## Placement, transforms and line measurements

- Choose each Line type, check that the type buttons and **Snap…** controls fit their rows, and find Object spacing directly under the Line type. Upright and Follow slope must be selectable for ordinary inventory lines. For a Free picked-up line, selecting alignment should opt into the current surface.
- Draw and edit a curve with three or four control points. Compare the **1–2, 2–3, 3–4** labels with straight point-to-point distances, including a height difference. Bending the curve must not turn those labels into total arc length. Existing placement spacing and length snaps still follow the curve.
- Check Brush Radius, Min spacing and Samples in one row; inline random rotation/scale; subordinate Include Subfolders; centered search text; and the Show/Hide hidden-row action.
- Open Advanced beside Placement while the section is collapsed and while Select is active. Prefer stable ground starts enabled. Check broad platforms, slopes, narrow supports and intentional edge placement with that option off.
- Restore a previously cached eligible asset and wait for automatic resize verification; there is no manual check button. Check modifiable, nonmodifiable, linked and native-plant sources, plus mixed selections. A scale lock should not imply that whole-object move/rotate is forbidden. A blocked mixed group must not be partly resized silently.

## Multiple parcels and publication

- Put a draft across parcels owned by different residents, and across two parcels with the same owner in one region. Compare each current/addition/projected figure and the separate shared-owner pool with About Land. Include a group-deeded parcel and an object merely set to that group.
- Push one parcel or shared pool over capacity. The associated local objects should be highlighted; select them from the parcel detail. Objects on unrelated parcels must retain their normal appearance. Unknown or stale data must not display as zero cost or a known safe total.
- Include a resized source whose new LI is not yet verified, a no-build destination, a no-entry boundary and an auto-return parcel. Make Live should review the exact selected/all scope, give actionable reasons, and never silently publish only an allowed subset.
- Publish a permitted measured scope. Watch server receipts and parcel refreshes while the queue runs: in-flight reservations must not be added to a count that already includes those objects. Confirm each published pose and scale. Unconfirmed objects remain reviewable.
- Clear a local draft, cancel once, then confirm. One Undo should restore the cleared local work. Make Live and Clear Draft stay equally sized at the bottom while the options scroll. Routine yellow paragraphs should not accumulate after ordinary actions; real save/publication errors remain available.

## Progressive textures: cold and warm

Use linked diffuse, PBR, foliage-alpha and sculpted examples, plus an intentionally blank/tinted prim. Compare the source, local preview and published object separately.

1. Choose a cold source whose geometry/face assignments arrive before its distinctive textures. It should become usable and release its temporary sample before cosmetic pixels finish. Place several copies, draw a line and paint a brush stroke while textures improve; every copy should update in place without losing edits.
2. Confirm the viewer still waits for missing object/face data, unresolved material definitions and sculpt image data needed to build geometry. A merely known material UUID is not a complete material definition.
3. Restart with the cache intact. Verified disk recipes should follow the same progressive rule without a fresh sample solely because base-color pixels are slow. Ambiguous old records retain their verification rules.
4. Interrupt a cosmetic texture download and retry normally. It should request the texture by UUID and must not rez a new sample. Check foliage transparency as the first pixels and finer levels arrive.

Earlier behavior and the v0.9.14 merge are documented in `docs/SCENE_BUILDER_34.md`. The current full gesture reference is `docs/ARRANGE_INTERACTIONS.md`.
