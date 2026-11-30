# Try Arrange 23

Extract the kit, run **Build Release.cmd**, and launch **Viewer-23-Release\aurora-viewer.exe**. In **About**, check that the version ends in **arrange.23**. For a session-only local workshop, run **Build.cmd**, then **Offline Demo.cmd**. Leave **Finalize after edits** off for the editing checks.

| Check | What to try |
| --- | --- |
| Browser | Open **Build → Arrange**. Inventory starts collapsed. Search for a hedge, select a pack, and cycle between short and long object names. Collapse the tree and cycle again. The arrows should stay in place. **Find original** should open Inventory at the actual object. |
| Hide and restore | Hide an Inventory item in Arrange, use **Show hidden** to restore it, then drag it into a pack. Move that link into another pack and remove it there. Confirm the Inventory original survives both operations. Use the Arrange prompt's “Don’t ask again” and check the main Inventory still uses its own preference. |
| Place and pick | With a source active in Select, click empty space once to enter Place. Click valid ground to place a copy. Return to Select with Esc, use the eyedropper on the local copy, and check its original becomes the active source. |
| Draw and remember | In Complex Curve, click A, B, B for a straight line. Click A, B, C, C for a basic curve. Use four distinct points for the full curve. Switch to Select, then back to Line. Complex Curve should still be active. |
| Smooth joins and Esc | In Continuous, draw one curved span. Aim the next handle along the direction the curve was traveling at its endpoint. Check the 180° guide, then move outside it to make a corner. Esc keeps completed spans locally and drops an unfinished tail. A second Esc goes to Select. Try **Finish chain** or repeat-click a shared endpoint to end the next chain. |
| Move and scale | Select a bench and Shift-select two hedges belonging to one line. Drag the bench to move the formation. Try the height and rotation controls. Ctrl+Shift exposes Stretch when every member is eligible. Undo the move and use a Ctrl-drag box to preview removing the line. |
| Local right-click | With the bench and hedge line selected, right-click a hedge. Check the local menu’s counts, delete the selection, and undo once. Both the bench and the guide with its members should return. Right-click a different object to check the scope changes. |
| Publish | In a region where you can build, select one saved local line and enable **Finalize after edits**. Change its object and spacing twice, then **Finish edit**. Only the completed row should be queued for publication. With automatic finalization off, select a subset of the remaining draft and verify **Make Live** offers selection or all with the expected counts. |
