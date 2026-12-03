# Scene Builder 33

Build 33 continues the recovered [Build 32 source](SCENE_BUILDER_32.md) on Aurora `455492caf`. Launch the optimized Windows viewer from `Viewer-33-Release\aurora-viewer.exe`. About should show `scene-builder.33`.

## Reopening a prepared object

Previously the viewer could retain a mesh, texture or material on disk while Scene Builder still needed a world copy to establish which parts and faces belonged to the inventory original. When Scene Builder prepares an eligible original from a verified temporary sample, Build 33 saves its shape or mesh references, local face transforms, and appearance settings in Aurora’s sealed object-cache folder. Mesh and texture data continue to use Aurora’s normal asset files. A loose copy already standing in the region can have in-world edits, so preparing solely from that copy does not create a persistent record. When the same account opens that original in a later session, Scene Builder can prepare it locally. Links in different packs that resolve to that original share the result.

A warm preview can still take time to appear after startup. The renderer must prepare geometry and upload textures to the GPU. Eviction, clearing the viewer cache, and changes affecting the original can cause a miss. The usual world-copy and temporary-sample paths remain available to eligible objects. A cached appearance supplies the local preview. Make Live still obtains a real object using the current simulator and inventory permissions.

Caching is scoped to a copyable inventory original owned by the account. If inventory hides its asset UUID, Scene Builder also checks the containing folder’s confirmed revision. Changing that folder can cause another cold preparation. Media-on-a-prim surfaces and viewer-local textures are examples of appearances that stay session-only.

The regional draft stores the user's placements. Asset packs store the user's source choices. Neither needs to be cleared to test a cold preview. Previews first prepared with Build 32 need to be captured once by Build 33 before they can use the new path.

## Checking a restart

Launch **Trace Scene Builder.cmd** after a Release build. Use one mesh object, a linked prim with a visibly offset child and a mixed linkset with distinguishable face materials. Record the time from opening the pack to the first ready object and to all three being ready, along with the number of temporary samples. Repeat after a full viewer exit, on the same account and grid, with the disk cache intact. In the viewer log, search for `Scene Builder restored preview`. A successful restore should use zero temporary samples for that original. Compare child positions, orientation, cutouts and per-face appearance at the same camera position. The [Windows walkthrough](SCENE_BUILDER_33_WALKTHROUGH.md#check-build-33) includes separate checks for cache clearing and real publication.
