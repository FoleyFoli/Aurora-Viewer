# Arrange in Build

Open **Build** and choose **Arrange** from the tool selector. Its controls occupy the main Build window in both the Aurora and Legacy layouts. Switch to **Edit**, **Create** or **Land** using the same selector. You can also right-click a copyable inventory object and choose **Place in world…** to start with that asset.

## Ready, Editing and Placing

**Ready** shows a cursor at the surface under the pointer. Choosing a pack, inventory object or eyedropper match remembers the source. Hover in Ready uses local scene geometry and does not request an inventory rez. Click an editable prop to select its linkset. Drag an editable prop to move it. Click clear terrain or a broad supporting surface to bring out a copy. The same deck can be selected with Shift-click or moved by dragging. On an ambiguous surface use **Start placing here** in the world context menu. A sky click has no destination.

The eyedropper can sample a world object belonging to another resident. It searches the builder’s eligible inventory originals. A recorded placement or an owned linkset’s verified inventory item can identify an exact source. A creator/name match requires confirmation, including when there is one candidate. A missing match offers inventory search. Placement uses the inventory original and its settings. The world object serves only to identify it.

In **Editing**, click a clear support to start placement or press Escape to return to Ready. In **Placing**, a fresh click commits a visible preview at a valid destination. Escape with world focus cancels an unfinished placement and leaves the selected source available for the next run. A field, open menu or picker handles its own Escape first.

## Hold and place a real copy

1. Select an inventory object or an asset pack. Click an eligible surface to stage the first copy. After the parcel check, the viewer asks the simulator to rez one inventory copy. You can see it in the world even if the original has no inventory picture.
2. Move the pointer to reposition that copy. Its full model and linked parts follow each rendered frame. On the staging parcel, simulator move messages are coalesced to about 15 per second while dragging. On another eligible parcel in the same region, the model follows your aim locally until you click. **Scene surface**, the default, follows the picked terrain or object face and works without the bridge. **Terrain only** follows ground elevation. **Navmesh** checks nearby layers from highest to lowest with Aurora’s bridge and requires a baked walkable surface in the current region. Navigation queries start on the first eligible frame and continue while the pointer moves. Between replies, the preview follows local surface geometry. If you click before the bridge confirms that spot, the viewer holds the clicked position for confirmation while you continue moving the mouse. An unavailable or unwalkable destination cannot be committed in Navmesh mode. The placement ray skips the held object and its linked children.
3. Click and release to leave that same copy at the displayed pose. The tool remains selected for another placement. A checked object repeats while Random Asset is off. A checked folder advances in pack order, and Random Asset draws another eligible object from the active pack.
4. Cycle to another asset to replace the uncommitted copy. While you use the Build controls, the replacement can appear at your last valid world target. Switching tools or closing Build requests removal of the held copy. The tool waits for the old copy to disappear before rezzing its replacement. A committed object stays where you placed it.

On **Scene surface**, a glass pane or other visible alpha-blended face supports the preview
across its full sheet. An alpha-masked fence or leaf supports it where the texture passes
the material's cutoff. Aim through a cutout to place on the surface behind it. While the
texture is loading, the viewer uses the texture's resident one-bit mask when available.
If neither mask is available yet, it uses the face geometry until the texture can resolve the contact.

The preview is a real simulator object. Other residents can see it, it counts toward land impact, and its scripts can run. Cancellation uses the normal viewer delete operation on the identified world copy. On a grid this can add a copy to Trash. The original inventory item remains in its folder. A lost connection before the simulator receives cleanup can leave the held copy in the world.

Rapid placements keep one preview request in flight. A placement click while the copy is still arriving is discarded. Once the viewer has the identifiable preview, a fresh click can place it. Parcel permissions and remaining land impact refresh automatically. The tool allows time for delayed object and cost replies. If the simulator leaves a rez unanswered or returns indistinguishable copies, the status explains when a normal placement click can retry. The viewer leaves unidentified objects alone.

To move the camera, Alt-click through the held object or one of its linked parts. The viewer looks for the surface behind it. During that mouse drag, Alt zooms, Ctrl+Alt orbits and Ctrl+Shift+Alt pans. You can switch between those combinations during the drag and release the modifiers and mouse in either order. A placed copy can serve as a camera target again. Right-clicking the held object or a linked child leaves the world selection alone, including with Ctrl held. After placement the object has its normal world context menu. When you open a world menu, the moving preview pauses. Select **Delete** on a placed object to remove that one object and return to the same placement tool. To return without choosing an action, press **Esc** or click outside the menu. Both the press and release of that click belong to the menu. The next deliberate world click can place an asset. A locked preview keeps its lock. Choosing **Edit** explicitly switches to normal Edit.

## Carry a preview across a parcel boundary

The deliberate click that starts placement requests the inventory object once after parcel admission. Crossing a parcel line, including going back and forth before the first rez reply arrives, keeps that copy and its identity. On another eligible parcel in the same region, your viewer draws it at the prospective placement point. The simulator still has it at the last position on the original parcel. Other viewers see that position until you confirm the move.

Click on the destination to move the same root there. The viewer checks the root, surface contact, build permission, object-entry permission and available land impact. If the parcels share a region-wide landowner allowance, the held object already uses some of it. A parcel drawing from a different allowance needs room for the measured cost. If the proposed dimensions have no usable measurement, adjust the size on the original parcel first. The next placement starts after the region confirms the move. Closing Build or changing assets after a transfer click lets the submitted move finish. If the viewer loses the reply and cannot establish the outcome, it leaves that exact object in the world. A denied destination or a region border leaves the held copy available for a different destination in the original region. If that region disconnects, a new preview requires a deliberate click or source change.

Asset Placement preserves the object's authored Temporary setting. Temporary mesh still uses parcel capacity, and the simulator can clean up a temporary object during a long preview. [Second Life mesh accounting test](https://wiki.secondlife.com/wiki/Mesh_Prim_Equivalence_test#Temporary_meshes) and [temporary object lifetime](https://wiki.secondlife.com/wiki/PRIM_TEMP_ON_REZ).

## Select and move existing objects

From Arrange’s Ready cursor, click an editable prop to select its complete linkset. Shift-click to add or remove a linkset. The default scope is your movable objects. **Include shared objects I can move** also accepts objects the simulator gives you permission to move. Uniform scaling requires Modify permission on every selected linkset.

- **Move the formation** by dragging a selected object and releasing it on the destination. For a move without holding a button, click **Move selection**, point at the destination and click. During a carry, use Ctrl to rotate, Shift to adjust the offset, or Ctrl+Shift to scale. Esc cancels the preview. Releasing a drag over the panel leaves the preview available for Apply or Cancel.
- **Free** is the initial movement rule for an existing selection. A group translation uses one common displacement. At a region edge or vertical limit, all roots stop together. A denied parcel transfer blocks a group commit.
- **Follow the ground** using **Scene surface** for terrain or nearby object geometry, or **Terrain only** for the landscape. Selected linksets are excluded from support picks. Each root uses the support beneath its own position. Horizontal spacing and heading relationships follow the group rotation and uniform scale. Changing from Free to a surface rule previews each root with its base resting on its own support. Returning to Free before applying restores the captured positions. **Upright** aligns to world up and offsets vertically. **Follow slope** aligns to each surface normal and offsets along it. All prims in a linkset move together.
- **Edit in place** using Offset, Rotation and Scale, then click **Apply**. The values start at zero offset, zero additional rotation and 100% of original size. Selecting alone preserves the installed pose. **Random Rotation** and **Random Scale** each draw one value for the whole formation when pressed. You can inspect the result, draw again, or cancel. The buttons operate independently of the inventory placement randomization checkboxes.
- **Undo or redo** a confirmed group edit with Ctrl+Z, Ctrl+Y or Ctrl+Shift+Z in Arrange. Placement and group edits share the most recent 32 world actions in this session. An edit is eligible once the simulator reflects the pose you are reversing. Replaced objects, changed link membership, changed transforms or lost permissions can prevent a reversal.

The moving group is a local preview. Other residents see the result when you confirm. A second edit to those same linksets waits briefly for the region to reflect their transforms, for up to two seconds. Other selections remain available. Each linkset must stay in its original region and parcel. A known-full parcel blocks an increase in size. The simulator determines the actual land impact of resized mesh. Different batches can be accepted or rejected independently by the simulator.

In both **Placing** and **Editing**, hold the right mouse button to look around. The preview stays at its world position throughout the camera gesture. When the contact is still on screen, the cursor returns over it. Placement resumes on the next pointer movement. Alt camera gestures also preserve the last placement ray.

## Assets and packs

**Packs** (the folder with a plus) opens the collection at **My Inventory / #Aurora / Asset Packs**. The navigation strip stays under a fixed-size preview, with the item and its pack named below the picture. Missing or loading inventory pictures show the normal object or folder icon. The double arrows browse packs and the single arrows browse assets. **Open** enters a selected pack and **Up** returns to its parent. Disabled actions retain their space.

On first use with a new collection, the viewer creates **Example pack**. It can copy up to two eligible scenery objects from the grid's Library into **#Aurora / Placement Samples** and put links to those owned copies in the example. A grid with no matching Library objects gets an editable empty example. Existing collections are respected. Personal inventory enters the collection when you explicitly add it.

### Choose and edit a pack

Open **Packs** to browse the expandable folder tree. Click a disclosure arrow to open or close a branch. Highlight a row, then click the checkmark at the bottom right to use it. Browsing, creating a folder or importing objects leaves the current placement selection in place until you confirm.

- **Check an object.** Checking *Pine* inside *Juno – Trees / Conifers* offers Pine first. The single arrows cycle through Conifers. With **Random Asset** off, the chosen object repeats. With it on, placing Pine draws another eligible object from Conifers. Enable **Include assets from subfolders** to extend the random pool into folders beneath Conifers.
- **Check a folder.** Checking *Conifers* enters that pack. Its eligible objects advance in order or shuffle with **Random Asset**. You can keep an empty folder for organizing and fill it later.
- **Add from Inventory** lets you mark several objects or folders and add them together. **Add Folder** creates an empty pack at the selected destination. Dropping inventory onto a folder adds its contents there. Dropping onto an object uses its containing pack. Dropping into the empty space below the rows uses the collection root.
- **Import a mixed folder.** For each eligible object, the manager creates an inventory link and keeps the folders leading to it. Notes, scripts, textures, empty branches and ineligible objects are skipped. Reimporting the same folder reuses matching paths and existing links. Eligibility requires an owned, copyable, individually rezzable object.
- **Edit a row.** Right-click for New Folder, Cut, Copy, Paste, Rename or Delete. The tree also supports F2, Delete and the usual clipboard shortcuts. Copying within the collection duplicates the pack structure and its links. Renaming or deleting an imported link changes that pack entry. The source object remains in personal inventory.

### Adjust the held copy before placing it

While aiming in the world, hold a modifier and move the mouse. The surface contact stays fixed while the preview changes. Release the modifier to keep the new value, then click normally to commit. Escape during a gesture restores the value from its start. When the gesture ends, the cursor returns to the surface contact under the object. You can also make multiple adjustments in sequence.

| Input | Effect |
| --- | --- |
| Hold Ctrl and move horizontally | Turn the held object. Moving right turns it clockwise about the placement axis. |
| Hold Shift and move vertically | Raise or lower **Offset**. Up increases the offset. |
| Hold Ctrl+Shift and move vertically | Adjust uniform **Scale** on an eligible object. Press the keys in either order. Up enlarges it. The Build status displays **Scaling** while the gesture is active. |
| Double-tap **Alt** | Lock the visible copy at its current surface contact. Double-tap again to resume following the cursor. You can also use **Lock position** in Build. |
| Press `[` or `]` | Choose the previous or next asset. These shortcuts match the inner arrows and can be rebound in Preferences → Shortcuts → Asset Placement. |

With the position locked, move the pointer to Build to edit numbers, orbit the camera, or type in chat or an IM. Two short taps of the same Alt key toggle the lock. An Alt-click, camera drag, scroll, or another modifier cancels the tap sequence. You can move directly from Alt to Ctrl+Alt to Ctrl+Shift+Alt when controlling the camera. A normal click in the world places the copy at the locked point. The next copy follows the cursor again. Cycling assets, changing the placement surface mode, or leaving the tool clears the lock. Reassign **Lock position** in Preferences → Shortcuts → Asset Placement.

**Upright** uses world Z for offset and rotation. **Follow slope** uses the surface normal for both. For example, on a tilted deck a positive upright offset lifts a planter straight up. With Follow slope selected the same value moves it perpendicular to the deck. Negative offsets move in the opposite direction.

The panel and the Shift gesture remember the offset of each original inventory item. For example, set a grass clump to −0.08 m and a paver to 0.02 m. Switching between them restores their respective values. Links to the same original share the offset across packs. A distinct inventory copy starts at zero. Set **Offset** to **0.00 m** to clear a saved value. Offsets persist on this computer for the current account and grid. In the offline workshop they last for the session.

Click a numeric field to type. The field arrows and the keyboard Up and Down keys change **Offset** by 0.01 m, **Rotation** by 0.1°, **Scale**, **Min scale** and **Max scale** by one percentage point, the local **X**, **Y** and **Z** dimensions by 0.01 m, and **Max object LI** by one LI. To cover more distance, hold the field and drag vertically. The farther the pointer is from the press, the faster the value changes. Hold above or below the starting point to continue adjusting, return to the starting point to stop, or release to finish.

With randomization off, each new copy starts at its inventory dimensions and rotation relative to the chosen surface orientation. **Scale** resizes all three dimensions proportionally, keeping any stretch you have made. **X**, **Y** and **Z** set individual dimensions in metres along the object’s own axes. The axis fields display millimetres of precision and their arrows step by 0.01 m. The reset beside Scale restores all three original dimensions. The separate reset beside Rotation removes the heading adjustment. Each reset applies to the held copy and leaves your remembered offset in place.

**Random Rotation** and **Random Scale** draw the starting pose for each copy. The minimum and maximum percentages sit to the right of the Random Scale checkbox. The default size range is 85%–115% of authored size. Hotkeys edit the current copy from the value already on screen. A manual rotation or resize survives movement and late simulator replies, including a click while the last resize is still pending. The subsequent copy gets its own draw. Set the range before rezzing or adjust it in the panel. At a strict LI limit, the viewer requires a measurement for the exact X, Y and Z dimensions. Stretching just X can change the cost even when the overall percentage stays the same. Each dimension must also stay inside the region’s prim size limits.

Uniform and per-axis scaling are available on a verified, modifiable single prim, including an eligible single mesh object. Linked assemblies support rotation and offset. Linden procedural trees retain their ground contact. Linden grass keeps its native terrain-draped shape. A fresh network rez uses the simulator's authored transform, then the viewer sends its placement transform once it identifies the new world copy. The local preview waits for its first pose so its original size or orientation does not flash during this handoff.

During a manual adjustment, the usual Build transform guides appear around the held object. Rotation shows a graduated ring with a moving marker and angle. Overall scale shows the bounding box, eight corners, percentage and dimensions. Changing X, Y or Z highlights the two faces on that local axis and shows their separation in metres. Offset draws the distance along world Z or the surface normal according to the selected orientation. You can read the guides during a hotkey gesture or a panel edit.

### Undo and redo

Use **Ctrl+Z** to undo and **Ctrl+Y** or **Ctrl+Shift+Z** to redo while placing. A held field drag or modifier gesture counts as one adjustment. Undo can restore the current preview’s earlier rotation, dimensions or offset. Once you place the asset, that placement counts as one world action. Ordinary text editing keeps its own shortcuts.

Arrange keeps one chronological limit of 32 recent world edits across placement and group movement during the session. Placing three bushes and pressing Ctrl+Z removes the third. Right-clicking the middle bush and choosing Delete records a deletion for that tracked bush. Undoing that deletion rezzes a fresh copy from its original inventory item at the saved pose. The replacement has a new world UUID and its scripts start as they would on a fresh rez. History covers placement transforms. Runtime state and later changes to an object’s contents are outside its scope.

Restoring a copy requires a current eligible inventory source, region access, build rights and sufficient parcel capacity. The viewer waits for simulator confirmation before advancing a world history step. The selected pack, next preview and any position lock are preserved while the operation is in progress.

The eye in the Build title bar toggles the placement highlight. The held object uses its normal materials with an optional faint edge and contact guide. This setting is saved independently of ordinary Edit highlights.

## Land impact

On the staging parcel, **340 (+13)** over **353 / 800** means that the copy accounts for 13 LI of the 353 in use. Clicking to commit it leaves that total alone. Rezzing the following preview can then increase usage. The footer retains the last reported total while refreshing the same parcel. It changes when the simulator reports a usage change or you enter another parcel. Unknown contributions are marked as pending until the simulator supplies the cost.

When the viewer has confirmed that you lack build rights at the target, the Land Impact footer reads **You do not have permission to build on this parcel.** The placement gate checks the destination, including the parcel containing the computed root. An unresolved parcel or a root across a parcel boundary has its own status. Moving back to an eligible parcel resumes the normal checks automatically.

A first preview of an unmeasured asset requires build rights, **Allow unmeasured objects**, no personal **Max object LI**, and at least 64 LI of reported headroom. A particularly expensive object can exceed that margin. The simulator decides whether it fits. When you enable the personal limit, the tool screens measured assets and sizes before rez. No-copy, worn and coalesced multi-root inventory objects are ineligible.

## Line and Brush

**Line** starts a local path draft. Click the surface to add a point, click the path to insert a point, or drag a point to reshape it. With the draft focused, Delete removes its selected point. With three or more points, Smooth bends the path through the anchors. The preview marks the candidate positions before Apply.

Choose the existing selection to distribute those exact linksets at equal distances along the sampled path. Apply commits the group edit. With **Face along line** enabled, the local +X of each selected root follows the horizontal path tangent. For inventory repeats, the spacing field controls the minimum interval and the preview shows how many copies fit.

**Brush** draws a local stroke. Radius controls the area covered, spacing is the minimum separation between proposed centers, and density controls how many candidates the stroke attempts. The marks stay in the world until cleared or submitted with Place. Use the selected inventory item or pack and its placement settings.

Inventory Line and Brush use Scene surface or Terrain and accept up to 32 copies in one parcel in the current region. Each subsequent copy goes through the same identity, permission, capacity and pose checks as the placement tool. Stop cancels unsent work and retires the currently staged copy. Each confirmed inventory copy is a separate Undo step. Random Asset off repeats the displayed inventory item for the batch. Random Asset on draws eligible items from the chosen pack. Confirmed copies remain. Position markers preview where the copies will go. A full-mesh ghost for every candidate, automatic mesh-end joining and tree-specific lean and clustering are still design work.

## Offline workshop

From the repository root, start the workshop in PowerShell.

```powershell
$env:AURORA_DEMO = "1"
$env:AURORA_DEMO_PLACER = "example"
cargo run -p aurora-viewer --locked
```

**Example pack** opens with two linked paving stones on a simulated parcel at 340 / 800 LI.
In Ready, click the plaza to stage a stone. Enable Random Rotation or change Offset and inspect the moving stone.
Place one, then switch to Edit while the next stone is still held. After cleanup the
parcel should read 341 / 800. To test importing objects into an empty collection,
start the viewer with `AURORA_DEMO_PLACER=fresh` in the same demo environment.

To compare glass and cutouts, keep the workshop settings and use
`AURORA_DEMO_ALPHA_MASK_AB=planes:1:blend:backing` for one run and
`AURORA_DEMO_ALPHA_MASK_AB=planes:1:mask:backing` for the next.
Both show the same striped panel three metres ahead with a blue wall three metres
behind it. Aim across the middle of the stripes. The blend supports the preview
across all four bands. With the mask loaded, two bands support the preview on the
front sheet and the other two reveal the blue wall as the target. Place a stone and
orbit to see the depth. All textures in this workshop are generated locally.

The [prototype study](OBJECT_PLACER_DESIGN.md) records the interaction research and proposed brush tools.
