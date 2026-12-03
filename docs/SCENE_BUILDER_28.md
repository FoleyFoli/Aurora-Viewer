# Scene Builder 28

Build 28 continues Build 27 on Aurora `455492caf`. Extract the Windows kit and run **Build Release.cmd**. The optimized viewer is `Viewer-28-Release\aurora-viewer.exe`. Use **Trace Scene Builder.cmd** to collect session timings.

## Returning to a pack

A simulator-measured original can show its last land impact and measured dimensions the next time you log in. Links to the same inventory original share one record across packs and regions on that grid. A distinct inventory copy starts with its own record. The pack browser rounds the simulator's reported cost the same way the regular Build floater does. Draft estimates use the conservative whole-LI ceiling at matching dimensions. Stretching one axis or choosing a new random scale can change land impact.

The viewer stores the original inventory item ID, a source-change fingerprint, the last measured cost and dimensions, and the authored-size cost when available. It also records the root dimensions and rotation, a native-plant flag, aggregate bounds and measurement times. The data is local to this viewer account and grid. Where aggregate bounds are available, a cold local preview draws a neutral ring at the object's measured footprint while the full appearance prepares. Scene Builder keeps the assembled 3D appearance in memory. The measurements contain no per-part shapes, mesh data, face assignments, textures, material maps, scripts or object contents.

Close the viewer and remove `scene_builder_object_info` in the account settings folder to clear these records. Existing asset packs, offsets and regional drafts use separate files. The offline demo uses its own synthetic scene.

## Cold previews and retries

Selecting a pack schedules eligible originals. If a parcel-information request times out or an identified sample's appearance stalls, Scene Builder can try twice more. The first retry becomes eligible after two seconds, and the second after six. The scheduler gives untouched pack members first chance and waits for the old temporary sample to retire before retrying its original. Hover the row's status icon for the attempt or final reason.

A simulator reply can arrive late. If the viewer cannot establish which object a rez created, or loses the identified root before cleanup, it stops that original and allows outstanding identity and cleanup checks to run. A region that refuses the overhead position also has a specific message. **Prepare previews on terrain** selects a different sampling site. Changing an object's permissions or the available parcel capacity can affect eligibility.

Eligible linked prims and meshes request high-detail geometry via the existing geometry workers. An ordinary texture download must produce its first displayable image. If the asset service reports a face texture missing or inaccessible, the preview can show the viewer's standard missing image on that face. Other visible faces still use their own textures.

## Make Live

Where a fresh session measurement covers both authored and requested dimensions, eligible placements may overlap while earlier copies await final confirmation. The reservation covers the larger measured cost. Previously unseen sizes are measured as they occur. A repeated measured size can benefit more than a row of independently randomized sizes.

A measured, original-size placement can also start while known temporary samples await deletion acknowledgement. Each removal must already have been sent for the identified world object. Their costs and the new placement must fit in the current ownership pool with 64 LI of headroom. Unidentified creations, unknown costs, tight capacity or a personal LI cap keep the relevant operations serialized.

## Checking a build

Use the Windows kit's [walkthrough](SCENE_BUILDER_33_WALKTHROUGH.md) with a prim linkset and a mesh, including an unchanged selection, a second login, a resized row and limited parcel capacity. Compare click to first visible copy, last visible copy and final confirmation separately on the same parcel. Build 27's [timing reference](SCENE_BUILDER_27.md) identifies the log fields. Use the eye immediately left of the eyedropper to toggle placement highlights.
