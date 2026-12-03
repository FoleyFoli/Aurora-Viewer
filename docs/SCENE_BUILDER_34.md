# Scene Builder 34

Build 34 merges the Aurora v0.9.14 stable release at `eed10a2105f72eb22969f02b092923ddfc8bfc6a` into the Build 33 fork at `c01d4d6f3fd004b793ccf9d3f32013019d9b79c2`. Its display version is `0.9.14+geed10a210.scene-builder.34` and its Windows file and product versions are `0.9.14.34`. The kit includes a source archive, its SHA-256, source commit/tree, and a complete patch based on Build 33.

The GitHub branch previously ended at Build 29. The restored Builds 30–33 have the same Git trees as their packaged sources. The published Build 33 commit is `e42425c65b526a69f3fce57670fd27908809498e`, with tree `f514791c695e76a8500b7a8fdd70295b8ea42a25`. The release merge is `3df4ea6df29e5f22c60706e44304cb3d75d8a81a`.

## Line guides

Start a Straight line from the end of an existing one. With **45°** angle snapping and a **1 m** length step, a 90° turn can snap to exactly **5 m** in one gesture. A previous segment drawn freehand at **1.40 m** supplies an additional target through **Match previous**. This also works when the previous segment is a curve. Length is measured along the authored curve using the same subdivision as object spacing. Each completed span of a Continuous chain can guide its successor. Exact endpoint or path snaps and the click-to-finish zone retain priority.

## Placement on uneven ground

Adjusting the offset of a single local object in Select calibrates its inventory original. Each member of a mixed Line or Brush pool applies its own correction. A row or stroke offset adds a common shift on top. A single-source manual resize carries to the next eligible placement of the same original in the session. If a preview restored from disk has no current resize measurement, **Check resize permissions** samples that original once. Opening the pack alone does not request a new sample. Restore on Offset clears the correction or common adjustment being edited.

**Prefer stable ground** rejects surfaces above the chosen slope limit, initially **60° from horizontal**. It also samples support around the object’s base. This distinguishes a broad platform from a narrow, level railing. Brush skips unsupported samples and can place its other candidates. A Line with an unsupported stop remains available for correction. **Upright** and **Follow slope** control how accepted placements are oriented. Turn stable ground off for deliberate edge placement.

## Scene Builder panel

The tool row ends with the highlight toggle and eyedropper. Source filters are always visible beneath the browser. Line modes and snapping or Brush radius, spacing and samples appear immediately below the divider. **Placement** starts expanded. **Transform** includes the three size axes on one row and Line object spacing. Sizes and brush radius display two decimals.

The footer groups parcel usage, selected LI and the draft’s object count and estimated cost. It can show projected parcel usage when the draft is measured and belongs to that parcel. **Clear draft** and **Make Live** sit below the figures. **Advanced Settings** contains shared-object selection, unmeasured-source eligibility and the maximum stable slope. Local editing saves to the draft. Explicit Make Live handles publication.

## Preview appearance

A cold capture now waits for the simulator texture entry, the rendered face’s current material records, and uploaded base-color pixels. Deliberately blank/tinted faces remain valid. Confirmed missing images use Aurora’s normal missing-image appearance. Optional normal, specular, and emissive layers can stream later. Build 33 disk records with an ambiguous default face require a fresh sample. Other eligible verified records retain warm-cache preparation. Compare cold preparation, warm restore and the world object separately when checking a missing texture.

The [Windows walkthrough](../tools/arrange-windows/TRY.md) covers these cases, including the 5 m corner, mixed object offsets, narrow supports, draft publication and the texture comparison. The [interaction map](ARRANGE_INTERACTIONS.md) describes individual gestures.
