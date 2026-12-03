# Archived Windows checks for Scene Builder 33

Run **Build Release.cmd**, launch `Viewer-33-Release\aurora-viewer.exe`, and check **About** for `scene-builder.33`. Open **Build → Scene Builder** and leave **Finalize after edits** off for local editing checks.

## Check Build 33

1. Build Release and launch **Trace Scene Builder.cmd**. Choose a pack containing your own copyable originals, without nearby live copies, media-on-a-prim or viewer-local textures. Include a mesh, a linked prim and a mixed linkset with distinct face textures. Leave **Finalize after edits** off. Record the number of temporary sample requests, the time to the first ready object and the time until all are ready. Place a few locally. Take a screenshot from an angle that shows each child and material.
2. Exit the viewer completely. Reopen the same account, grid and draft without clearing the cache. Open the same pack and compare the times, sample requests, and appearance against the first run. Search the viewer log for `Scene Builder restored preview`. A restored original should require zero temporary samples. Repeat through a link to the same original in a different pack. Switch between Place, Line and Brush and check that all use the same restored object.
3. Test a pack containing one previously prepared original and one new original. Check that the warm preview appears and the new item follows ordinary preparation. Publish a few restored placements with **Make Live** and check the real object count, materials, transforms and remaining draft entries.
4. For a deliberate cold-cache comparison, close Scene Builder, use the viewer’s **Clear cache** command, allow it to finish, then restart. This also clears unrelated viewer assets. Reopen the same draft and pack. Your placements and source choices should remain, and eligible objects should prepare again. Compare the three runs using the same trace fields.

## Check Build 32

1. Ctrl-click five objects in different packs. Shift-click a range in an expanded folder, then Ctrl+Shift-click a second range. Include a parent folder and one of its linked originals. Check the highlighted rows, distinct eligible count, asset arrows, and browser LI. With random objects enabled, stamp in Place, draw in Line and paint in Brush. Every object should come from the resulting pool. Save and reopen the line and check the same choices remain available.
2. Select several placed objects, including one live linkset and one local line. Check the selection LI as you add or remove them. Each placed line member counts once. A missing measurement shows as unknown. Fold Object options, Placement and Transform in a narrow floater, then expand each one and check the controls begin inside the heading.
3. Draw part of a curve. Hold Shift and move vertically for height, Ctrl and move horizontally for each member’s rotation, or Ctrl+Shift and move vertically for eligible scale. Release after each gesture and undo once. Check that the guide and spacing stay fixed. Repeat on an editable saved line and use a stationary Ctrl+click on unfinished input.
4. Start a cold pack, select world objects, switch tools, start Make Live and choose a different cold pack. Leave the selection alone. When publication clears and the parcel has capacity, watch the new pack begin. Hover the amber clock and check that elapsed time refers to the displayed stage.
5. Compare Make Live on the same parcel with two repeated assets and a one-off. Include a tightly spaced row, check the first appearance, last appearance and final confirmation in the trace, and verify every position and the exact world count. Re-run on a tight parcel. See the Build 31 checks below for late-reply scenarios.

## Check Build 31

1. Build Release, launch **Trace Scene Builder.cmd**, and open a cold pack with several distinguishable originals. On a parcel with ample free land impact (LI), check that several items can be waiting for the simulator at once. Record the first and last Ready times. Repeat with a different cold pack on a tight parcel and compare the peak simultaneous samples.
2. While two pack items are waiting to be identified, publish several already prepared rocks. Watch for the grass or rocks already sampled to finish or resume, and verify that temporary samples are removed once. The history should associate each event with the correct item.
3. With an unconfirmed marker and several independent local placements, use **Make Live**. Check that the eligible local placements become real exactly once, the unconfirmed marker remains available for review if still unresolved, and the final count agrees with the parcel. Repeat after reopening the regional draft.
4. Compare a 300-object batch on the same parcel as Build 30. Keep the sources, poses, and sizes the same. Record click to first appearance, last appearance, and final confirmation. Capture the matching viewer log along with any item that still fails.

## Check Build 30

1. In Place, set Offset high, release the control, press **Ctrl+Z**, then **Ctrl+Y**. Repeat for rotation and scale. In Brush, drag Radius and undo once. In Line, pin two points in Complex Curve, undo one point, redo it and finish the line. Make a new edit after Undo and check the old redo is gone.
2. Draw a long straight line across a ridge and hollow, then try Curve and Continuous. Inspect the line from a low, oblique camera angle. Try clicking a visible segment and an anchor at two zoom levels. Compare Place and Brush on dark ground and light rock.
3. In Select, move two independent local objects of different heights from level ground onto a slope or steps using **Scene surface**. Inspect each object's contact and spacing. Repeat the body drag with two eligible world roots. Check Free, Terrain, Follow slope, release and undo.
4. Start **Trace Scene Builder.cmd**, then open a cold pack containing the Mossy Rock variants, if available. If a sample stalls, look for another named item advancing during the wait. Select the failed row and hover its warning. The settings below the browser should stay in position.
5. Use a repeatable draft of about 300 placements on the same parcel. Record how many are distinct originals, resized or tightly spaced. Time Make Live to the first visible copy, the last visible copy and the final confirmation. For a clean timing comparison leave this run alone. Check the published count, duplicate copies, transforms and remaining markers.
6. In a separate run, mix brush and Place entries. Begin Make Live, then right-click and right-drag over unsent brush placements. Check the erase colour throughout the drag, that the erased entries disappear from the queue, and that a hand-placed object survives. Release and paint another stroke.
7. When there is an unconfirmed placement, click **Clear draft** once, including when only the marker remains. Check that the marker disappears after reopening. If the simulator had already created a copy, it can still be present in the world. Undo should restore only unsent local entries.

## Build 29 regression checks

1. Launch **Trace Scene Builder.cmd** after building Release. Select a cold pack with a prim linkset and a mesh. Compare time to first usable item and time until the pack is ready on the same parcel as your earlier build. Inspect the individual object names and stages in debug history.
2. Place several local entries. Include an unscaled copy and a rescaled copy of a modifiable single prim. Use **Make Live** during pack preparation. Compare time to first world object, time to the last visible placement and time to confirmation. Check the number of real copies, their positions and their dimensions.
3. If a placement is unconfirmed, use **Clear draft** and compare the remaining world copies with the objects you can select in the ordinary Build tool. Check for a surviving temporary object before asking the viewer to rez the same item again.
4. In Place, Line and Brush, fold **Object options**, **Placement**, and **Transform**. Check the mode controls, switch modes and restart the viewer. Confirm your choices persist and the selected object and Make Live controls are still reachable.

## Previous release regression checks

1. Open a pack with a linked prim product box and a mesh rock. Let at least one object prepare. If a recoverable appearance failure occurs, leave the row alone. Watch other items advance and hover the failing row for its attempt number or final reason. An unidentified rez or a direct refusal to rez overhead has its own stop reason.
2. Place one of the measured originals in a local draft. Quit the viewer, log in to the same account and grid, and return to the parcel. Check the original's saved LI, the placeholder size and the transition to full appearance. A link to the same original in another pack should show the same measurement. A new inventory copy has its own record.
3. Compare a Make Live batch at authored size with a batch at one repeated measured size and a batch with random scale. Check the world count, dimensions, parcel capacity, and absence of leftover temporary samples. Launch **Trace Scene Builder.cmd** for timings.

## Five-minute controls check

1. In Place, confirm **Prefer stable ground** is on. Set Rotation to 37°, stamp three copies, then rotate once with Ctrl-drag and stamp a fourth and fifth. Each new preview should keep your last manual heading. Try random rotation, then turn it off to recover the manual heading.
2. Click the eye immediately left of the eyedropper. Confirm the outline changes, the original eye/crossed-eye glyph switches, and the eyedropper stays unarmed. Click the dropper separately.
3. Select two objects, drag one, and release over valid ground. Move the cursor again. Both objects should stay at the dropped position and remain selected. Undo once. Repeat with one object, then release over the Build panel and confirm the drag ends at the starting pose. Right-click **Move selection** separately to test click-to-drop.
4. Open Line. The shape picker should be directly above Offset. Finish a straight line, enable **Snap to lines**, and start the next line on its visible endpoint marker. Verify two lines exist. Try an interior joint and a path marker, then click a member away from a marker and drag a handle to edit the existing line. Reopen a saved line with its stable-ground preference off and confirm that preference survives.
5. In a draft session, select a movable live object you own and repeat the drag/release check. Verify its final position, undo, and test again with two selected live roots.

## Timing a cold pack and Make Live

Launch the optimized viewer with **Trace Scene Builder.cmd**. Choose a previously unused pack containing at least four distinct copyable objects. Record time to the selected object's usable preview, time to the last ready item, and time until the final sample disappears. Repeat with the same pack warm. Cancel a cold batch while several samples are active and verify cleanup.

On the same parcel, compare a manual inventory drop, one Make Live placement, a row of 20 copies, and a mixed batch alternating two already measured originals. Record time to the first visible copy, time until the last appears, and time to final confirmation. Verify counts, rotations, sizes and remaining local markers. Repeat with limited parcel headroom and a resized item.

In `%LOCALAPPDATA%\Aurora\AuroraViewer\data\logs`, open the matching `aurora-<pid>.log` and search for `Scene Builder`. Cache records identify queue/preflight, first response, verified identity, the first outstanding appearance requirement, time spent in local capture calls and removal acknowledgement. Publication records identify the request source, capacity waits, world update, identity, pose and LI. Times labeled **from send** are cumulative. The records for different objects can overlap. Use the same source and parcel for comparisons.

## Try the Build 26 controls

1. Alt-cam to an object while in Place, click **Cancel**, then press **Esc** in the viewport. Check that the camera returns to your avatar. Repeat with an ordinary object selected. Press Esc once during a live line gesture and check that it cancels that input first.
2. Prepare a copyable, modifiable single-root source. In Place, Line and Brush, compare **Offset**, **Rotation**, **Random rotation**, **Scale**, **Random scale**, and **X/Y/Z**. Lock **Z**, vary Scale, and place several copies. Compare their height in the local preview and after **Make Live**.
3. Start two lines on empty ground with the same shape. Click a member away from a visible snap marker, or turn off **Snap to lines** and click the first guide to reopen it. Move the camera away and reopen it with **Find line…**. Press **Delete** on the selected line, then undo. Repeat with an explicitly selected point on a shape that permits its removal. Check that Delete on a protected point leaves the line intact.
4. Check **Selection options** across all four tools. Use **Pick object from scene** and **Use as placement source** on a world object and a local preview. An empty selection should leave no count or secondary eyedropper.
5. With the viewport active, delete two selected local objects and undo once. Select an eligible live object you own that has no copy permission and check for the viewer’s usual Delete confirmation. With a text field focused, Delete should edit the text.

## Recheck the Build 24 failure

1. Open the same regional draft and select a copyable inventory object whose local placement still shows a circle. Stand on buildable terrain and enable **Prepare previews on terrain**. Check that the sample appears, is removed after capture, and the existing circle acquires the object's appearance. Try a second object without reopening Scene Builder. Turning the option off restores overhead sampling.
2. With **Finalize after edits** off, place one original-size local object a few metres above ground. Use **Make Live** and confirm the selection. Verify one world copy at the saved height and rotation. Repeat with a row of three copies. Verify the world count and the disappearance of their local markers. To exercise a cold source with an unknown land impact, use a parcel with sufficient room and the appropriate unknown-impact setting.
3. Open an existing draft from Build 24 with a previously unconfirmed placement. Choose **Review unconfirmed** next to **Make Live**. Check the parcel at the indicated position. If the copy exists, use **Found · Clear marker**. If it is absent, use **Missing · Return to draft**, then **Make Live**. A new submission may also show an initial terrain position or a vertical range on a supporting object. Check both the destination and the indicated area.
4. In **Complex Curve**, left-click A, B and C. Quick right-click to remove C, place a different C and finish the curve. Repeat using Ctrl+left-click and the panel's **Undo last point**. In **Continuous**, finish one span, start the next, then quick right-click. The finished span should remain editable and the unfinished tail should disappear. Check that a right-drag still operates the camera and a right-click in idle Line still opens the usual menu.

## Other Arrange checks

| Check | What to try |
| --- | --- |
| Overhead preparation | Stand with a second viewer nearby. Select a cold pack in Scene Builder, leave the tool in Select and watch both views. Record the first sample’s height, the first Ready indicator and the disappearance of the sample. Try a 64 m selection limit, then a limit below 32 m. Check that the last case leaves the sample deferred. A confirmed existing copy can provide the appearance without a new sample. |
| Browser state | Select a pack containing duplicate links and a subfolder, change the subfolder option, cycle the active object, then collapse the browser. Check the active object's name, object icon and readiness match. Warmed members should appear immediately on reuse. |
| Mixed linkset and detail | Try a mesh root with a rotated hollow prim child, then a prim root with a mesh child. After the sample disappears, rotate each local preview and zoom close to its silhouette and cutouts. Try a rigid object with flexible parts and check the static preview badge. Compare the distant and close views of many trees. |
| Switch line shape | Pin A and B in Curve, choose Complex and click C and D. The original pins and selected asset should survive. Try switching back before the next click. Then switch after pinning a bend in the second span of a Continuous chain. Check the first span's shape and hedge spacing, save, reopen and undo. |
| Brush | A left click paints once. Left-drag paints and right-drag erases. Neither button latches the next stroke. Make two passes over the same patch with Avoid crowding on. Turn it off for a denser second pass. Check Ctrl spacing, Shift height and Ctrl+Shift radius against their on-screen measurements, then check native Alt+left camera control. Undo a local stroke. A hand-placed cabin and Line hedge should survive an erase sweep. |
| Surfaces | Move over upright grass cards on terrain, a mesh grass bank, rubble and a raised deck edge. Watch both the cursor and painted objects. Try a bank with grass cards in the same mesh. Compare Prefer stable ground with exact Scene picking on a wall or narrow ledge. |
| Make Live timing | On the same parcel, compare a manual inventory drop, a single Make Live, a row of 20 identical objects, and two consecutive batches of ten. Record click to first visible object, first to last visible object, and time to final confirmation. Repeat with a cold asset, a warm asset, and close to the parcel LI limit. Check every final transform and exact count. A newly edited or removed copy source must be skipped. |

The viewer log records total Make Live time and the confirmed object count. To capture a failed test, launch from the extracted kit with the commands below. The log includes the failed sampling mode and reason, or the Make Live pause reason. Successful publications include the first network update, verified identity, final pose and land-impact timing.

```powershell
$env:RUST_LOG = 'info,aurora_viewer::build::object_placer::prepare=debug,aurora_viewer::build::object_placer::publish=debug,aurora_viewer::scene::arrange_preview=debug'
& '.\Viewer-31-Release\aurora-viewer.exe'
```

## Earlier Arrange behavior

| Check | What to try |
| --- | --- |
| Browser | Open **Build → Scene Builder**. Inventory starts collapsed. Search for a hedge, select a pack, and cycle between short and long object names. Collapse the tree and cycle again. The arrows should stay in place. **Find original** should open Inventory at the actual object. |
| Hide and restore | Hide an Inventory item in Scene Builder, use **Show hidden** to restore it, then drag it into a pack. Move that link into another pack and remove it there. Confirm the Inventory original survives both operations. Use the Scene Builder prompt's “Don’t ask again” and check the main Inventory still uses its own preference. |
| Place and pick | With a source active in Select, click empty space once to enter Place. Click valid ground to place a copy. Return to Select with Esc, use the eyedropper on the local copy, and check its original becomes the active source. |
| Draw and remember | In Complex Curve, click A, B, B for a straight line. Click A, B, C, C for a basic curve. Use four distinct points for the full curve. Switch to Select, then back to Line. Complex Curve should still be active. |
| Smooth joins and Esc | In Continuous, draw one curved span. Aim the next handle along the direction the curve was traveling at its endpoint. Check the 180° guide, then move outside it to make a corner. Esc keeps completed spans locally and drops an unfinished tail. A second Esc goes to Select. Try **Finish chain** or repeat-click a shared endpoint to end the next chain. |
| Move and scale | Select a bench and Shift-select two hedges belonging to one line. Drag the bench to move the formation. Try the height and rotation controls. Ctrl+Shift exposes Stretch when every member is eligible. Undo the move and use a Ctrl-drag box to preview removing the line. |
| Local right-click | With the bench and hedge line selected, right-click a hedge. Check the local menu’s counts, delete the selection, and undo once. Both the bench and the guide with its members should return. Right-click a different object to check the scope changes. |
| Publish | In a region where you can build, select one saved local line and enable **Finalize after edits**. Change its object and spacing twice, then **Finish edit**. Only the completed row should be queued for publication. With automatic finalization off, select a subset of the remaining draft and verify **Make Live** offers selection or all with the expected counts. |
