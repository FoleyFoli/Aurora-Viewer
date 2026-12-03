# Try Scene Builder 34

## Build and open

1. Extract the complete kit and run **Build Release.cmd**. Open `Viewer-34-Release\aurora-viewer.exe` and check **About** for `0.9.14+geed10a210.scene-builder.34`. In Windows file properties, confirm both numeric versions read `0.9.14.34`. For a development build with the focused tests, run **Build.cmd -Test**.
2. Open **Build → Scene Builder** at minimum floater width. Check the tool buttons and the adjacent highlight and eyedropper buttons. Under the object selector, check **Random Object**, **Include Subfolders** and **Max object LI**. On fresh preferences, **Placement** opens expanded. Repeat at a wider floater width and check the XYZ fields and Line spacing row for clipping.
3. Open **Advanced Settings**. With new preferences, **Allow unmeasured objects** is checked and the maximum stable slope is 60°. Check that **Clear draft** and **Make Live** remain reachable at the bottom of the panel. Run **Offline Demo.cmd** after a development build for pointer and panel checks without signing in.

## Line snapping

1. Draw a 5 m Straight line with the default 1 m length step. Start a separate Straight line from its endpoint, turn through 90°, and approach 5 m. Look for both angle and length next to the cursor. Confirm the result, then check that each saved line remains independently editable.
2. Draw a freehand 1.40 m line, using **Length step** off if desired. Turn it back on. At the connected endpoint try 1.40 m, 2 m, and 5 m in succession. **Match previous** should offer the 1.40 m target along with the regular increments. Keep the pointer between snap bands for a freehand length. Switch off **Match previous** and repeat.
3. Turn **Angle snap** to 45° and check diagonal and right turns on both sides of a rotated line. Choose 90° and confirm that the diagonal becomes free. Choose Off to isolate length snapping. Start a disconnected line to check that the last unrelated freehand length is absent.
4. Draw a Curve or Complex Curve. Move its final endpoint near a measured target and check the length along the curve. The pinned handles stay in place. Start another line at that endpoint and match the curved segment’s length. In Continuous, check the incoming tangent at the next join and compare the next length against the preceding span. Try Finish chain, Esc, and Undo/Redo. In a mixed chain ending in Straight, edit an earlier curved span and check that its curve-specific guides still work. Snapping settings and object spacing are independent.

## Per-object size, offset and stable ground

1. Use two copyable, modifiable, measured objects with different base positions. Place one, select it alone and adjust its Offset until it sits correctly. Repeat for the other with a visibly different correction. Draw a mixed line and paint a mixed brush stroke. Check each source uses its own correction. Adjust the row or brush offset, then Restore it and verify the original per-object differences are still visible.
2. Resize one eligible original, including a single-object edit in Select. Place it again, switch to a differently sized object, then return to the first. Verify the first size is retained for that original, the other keeps its own size, and the scale controls and Ctrl+Shift gesture agree. Check a locked dimension and random scale separately. Moving or scaling a group should keep its group edit scoped to the selected instances. After restarting with the same pack, use Check resize permissions on a restored, eligible original, then resize and place a second copy.
3. With **Prefer stable ground** on and a 60° maximum, try a broad gently sloping deck, a steep face, and a railing narrower than the object’s base. Compare Upright and Follow slope on an accepted deck. For a broad asset, a narrow support or a drop under its base should reject the placement. A narrow asset can still fit. Disable the stable-ground option for an intentional edge placement.
4. Drag the Brush across a deck edge over lower terrain. Verify that unsupported samples are skipped and accepted neighbors stay on the intended surface. Draw a line with one unsupported stop and verify it stays uncommitted until you move it or change the placement rule. Compare the accepted poses before and after Make Live.

## Land impact and draft publication

1. Select a measured local object, multiple local objects, then a whole line. Compare the selected estimate with the separate parcel usage and draft totals. Try an unmeasured object. The known subtotal and pending count should remain distinguishable. A projected parcel total should require usable costs and matching parcel data.
2. Place an object, finish a line, and release a brush stroke. Editing or completing each gesture must leave its result in the local draft. With a strict subset selected, open **Make Live** and check the Selection/All action and confirmation. Verify the resulting world count, dimensions, positions and rotations. On a remaining unsent group, **Clear draft** followed by Undo should restore the local entries.
3. Try a parcel with insufficient capacity and a source with unknown LI. Allowing unmeasured objects changes eligibility for the source pool. The ordinary parcel, permissions, and publication checks still apply.

## Cold and warm preview appearance

Use the same account and parcel for both runs. Include a linked object with clearly distinguishable per-face diffuse textures, one PBR object with a recognizable base color or map, and a deliberately blank or uniformly tinted prim. Choose owned, copyable originals without nearby live copies or an already-resident copy of the distinctive texture. Use **Trace Scene Builder.cmd** to record times and sample counts.

1. Compare each original with its local preview at first preparation. Watch for a temporary placeholder being accepted as the finished appearance while face data, textures or materials arrive. Check every child face and confirm the intentional blank face can complete. An optional normal, specular, or emissive map may continue streaming after the base color appears. A confirmed missing image may show the viewer’s normal missing-image fallback.
2. Exit the viewer fully and restart with the cache intact. Compare the same previews and inspect whether verified originals can restore without a fresh temporary sample. If opening a Build 33 disk record containing an ambiguous default face, expect one new preparation. For a cold comparison, use an unprepared original. Keep your pack and draft files in place.
3. Publish a representative object with **Make Live** and compare it with the recorded original. Record whether any visible discrepancy occurred on the cold sample, warm restore, or published object. For a report, include the original type, face/material involved, elapsed time, and the relevant Scene Builder trace entries.

Earlier Windows walkthroughs are preserved under **docs/SCENE_BUILDER_33_WALKTHROUGH.md** in the source archive.
