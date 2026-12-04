# Scene Builder interaction map

**Build 35 · Scene Builder fork.** A local object is a placement in this computer’s saved regional draft. A live object is in the region. Open **Build → Scene Builder** to start in **Select**. **Place**, **Line**, and **Brush** use the active inventory object shown between the arrows.

[Object browser](#picking-objects) · [Right-click](#viewport-right-click) · [Selection and transforms](#select-and-transform) · [Line](#line) · [Esc and camera](#camera-cancel-and-keyboard) · [Make Live](#local-drafts-make-live-and-clear) · [Open decisions](#open-decisions)

<a id="next-design-review"></a>
<a id="planned-interactions-for-a-later-build"></a>

The [Build 22 map and original Build 23 proposals](https://github.com/FoleyFoli/Aurora-Viewer/blob/31f66a6c0c07ef8d5a74091734026393ba0f0fb4/docs/ARRANGE_INTERACTIONS.md) preserve the earlier design decisions. The [Build 35 notes](SCENE_BUILDER_35.md) cover automatic picking, progressive textures, contextual keys, per-parcel review and viewport previews. The [Build 34 notes](SCENE_BUILDER_34.md) cover the stable Aurora merge, snapping, per-object placement, and cache readiness. The [Build 33 notes](SCENE_BUILDER_33.md) explain cross-session preview reuse. The [Build 32 notes](SCENE_BUILDER_32.md) cover multi-selection, tool gestures, and publication scheduling. The [Build 31 notes](SCENE_BUILDER_31.md) cover parcel-aware caching and continuing publication with unconfirmed rows. The [Build 30 notes](SCENE_BUILDER_30.md) cover tool history, surface interaction and the publication window. The [Build 29 notes](SCENE_BUILDER_29.md) cover cache progress, Make Live recovery, Clear draft, and folding panels. The [Build 28 notes](SCENE_BUILDER_28.md) describe object measurements, automatic retries, and Make Live. The [Build 27 notes](SCENE_BUILDER_27.md) cover the control changes and timing logs. The Windows kit includes a [hands-on walkthrough](../tools/arrange-windows/TRY.md).

<a id="picking-assets"></a>

## Picking objects

| Action | Browser behavior |
| --- | --- |
| Open the browser | Starts the Inventory branch collapsed. The selected row, eligible folder members, and active object have separate indicators. The active name sits between full-width navigation arrows. |
| Search or expand a folder | The search field shares the pinned header with folder and link actions. Search can find rows in collapsed branches and shows their paths. Typing, opening a branch, dragging a row, or opening a context menu leaves the current placement source alone. Choosing a result applies it. |
| Choose a folder, choose one object, or cycle the arrows | Keeps the active tool. With one editable line selected, an explicit source change updates that line. With a mixed selection, it sets the source for future placements. Arrows on a randomized line preserve already assigned objects. |
| Ctrl-click or Shift-click rows | Ctrl-click toggles an object or folder. Shift-click selects a range in the visible tree order. Ctrl+Shift-click adds the range. The resulting pool combines eligible originals across packs and counts duplicate links once. Asset arrows, random choice, Line, Brush, and background caching use the same pool. |
| Collapse or resize the browser | Collapse keeps the active object’s icon, cache status and name above the arrows. Expanding restores the tree. A long expanded tree scrolls inside its own area. The settings underneath scroll separately. |
| Right-click a row and choose **Find original** | Opens Inventory at the original object or folder. A pack link leads to its target. |
| Drag inventory objects into a pack, or move a link between packs | Inventory → pack creates a link. Pack link → another pack moves the link. Moving onto its current folder does nothing. The browser accepts pack folders as destinations. Use **New Folder** and **Add from Inventory** to manage a pack. |
| Delete an ordinary Inventory row or folder | **Hide from Scene Builder** excludes that occurrence or subtree. Its original stays in Inventory. **Show hidden rows** and **Restore to Scene Builder** reverse the exclusion. A separate pack alias can still point to the same original. |
| Delete a pack link | **Remove link from pack** removes the link. A real object stored inside a pack gets **Hide from Scene Builder**. **Don’t ask again in Scene Builder** belongs to this browser. Inventory has its own confirmation preference. |
| Turn on **Random Object**, **Include Subfolders**, or edit the LI rules | Place can shuffle eligible originals. Line and Brush make repeatable choices per slot. **Max object LI** limits measured objects. With the cap off, **Allow unmeasured objects** admits unknowns under the existing land-capacity rules. |

The highlight toggle and eyedropper are at the right of the tool row. The fixed row below the asset selector contains Random Object, Include Subfolders, and Max object LI. Tool-specific controls come next, above Placement and Transform. Placement starts expanded on fresh settings.

**Eyedropper.** Arm the dropper and aim at an object. A local preview or placeholder supplies the inventory original recorded for that individual placement, including one member of a randomized line. A live target uses a verified original or automatically selects the best eligible inventory match. Cached geometry and face appearance outrank name-only matches; equally strong matches prefer the current source pool, then Asset Packs. An approximate match has a brief status. No match keeps the existing source. Select changes to Place after a successful pick; Place, Line and Brush keep their mode. Esc leaves the previous source and edit intact. Routine preparation messages stay out of the object browser. Development builds provide timestamped **Scene Builder debug history**.

[Browser and pack actions](../crates/aurora-viewer/src/build/ui/browser_commands.rs) · [Eligibility and exclusions](../crates/aurora-viewer/src/build/object_placer_source.rs) · [Sampler](../crates/aurora-viewer/src/build/arrange_sampler.rs)

<a id="viewport-delete-and-scale"></a>

## Viewport right-click

| Where I click | Selection and available actions |
| --- | --- |
| A local preview or its marker in Select, Place, or idle Line | Opens a compact menu for its actual draft ID. Right-clicking outside the current selection selects that object or its whole editable line. Right-clicking a selected member keeps the group. The header counts local objects, live objects, and selected lines. |
| A local-only selection | **Move selection**, **Make Live**, **Delete selection (count)**, and **Deselect** act on the captured selection. One editable line also offers **Edit line**. **Use as placement source** chooses the clicked member’s inventory object. **Find original** opens that object in Inventory. Make Live uses the same confirmation as the panel. |
| A selected member of a combined local/live group | Shows the two counts. Combined deletion is disabled. Deselect or choose a local-only or live-only selection. Local Undo can restore local placements. Simulator deletions use the viewer’s normal permission and confirmation path. |
| A live-only group | Right-click a selected member for the regular world menu, including permission-checked Delete selection with the captured count. Other world actions keep their usual target. A single live object uses the ordinary Delete command. In Brush, pressing the right button starts an erase stroke and releasing ends it. |

Deleting a local row removes its guide and all its members once. A bench plus six hedge members is seven local objects and one line. One Undo restores all seven and the guide. While entering line points, a quick unmodified right-click backs out of the current input even when a local preview is underneath the pointer. Right-drag keeps the camera gesture. A marker awaiting simulator confirmation intercepts the click so it cannot open the menu of an object behind it. Selection changes, a stale region, an incomplete row, or a queued object block the local delete. [Menu actions](../crates/aurora-viewer/src/app/arrange_menu.rs) · [Scope and picking](../crates/aurora-viewer/src/build/object_placer/selection_menu.rs) · [Local journal](../crates/aurora-viewer/src/build/local_draft.rs)

## Select and transform

A manual rotation carries into the next placement. Editing the size of a single eligible local source in Select or Place carries that size into later placements of the same original during this session. Different originals keep their own size. Randomization draws separately for each placement. Editing the offset of one local object also calibrates that original for Place, Line, and Brush. A group movement remains a change to those instances.

The gear beside the **Placement** heading contains Ground, Assets and Selection options, including **Prefer stable ground** (initially on), maximum slope, **Allow unmeasured objects**, and **Include shared objects I can move**. Allow unmeasured objects starts enabled on fresh settings. An explicit Max object LI limit still excludes unknown costs. The selection summary shows the land impact of selected world roots and local placements, including each member of a selected line. Draft costs are estimates. A partial measurement shows the known subtotal and the number still unknown. The browser pool summary counts each eligible original once at its authored size. While Scene Builder is open, an eligible world object also offers **Use as placement source** in its context menu.

| Action | Browser behavior |
| --- | --- |
| Hover, then click an object | Outlines the object. A local line member also shows its guide and selects the whole editable row. Clicking an object keeps it stationary. |
| Click empty ground or sky | Clears scene selection and stays in Select. Change tools explicitly using the panel, bottom strip or contextual shortcut. |
| Drag from empty space, Shift-click/drag, or Ctrl-click/drag | Plain drag replaces the selection. Shift adds and Ctrl removes. The box previews changes while dragging, including the full eligible line. The operation is set at mouse-down. |
| Drag a selected local object, or choose **Move selection** | Body drag picks up the current formation past the drag threshold and drops on release. **Move selection** gives hands-free aiming and click-to-drop. Esc restores the starting poses. A line’s guide travels with its objects. |
| Adjust the moving selection | Shift or the offset shortcut (default V) changes height, Ctrl turns it, and Ctrl+Shift changes eligible uniform scale. Move over uneven ground preserves relative spacing and heights. Uniform scale deliberately changes sizes and spacing about the group pivot. |
| Inspect a local selection | One independent object exposes placement transforms and numeric editing. A group exposes common height, rotation, and scale adjustments, including mixed starting values. One selected line exposes its saved source, spacing, and object offsets. Choose **Line** or **Edit line** to reshape its handles. |
| Hold Ctrl+Shift in idle Select | Shows the native Stretch gizmo when the selection qualifies. Drag a handle to scale. Eligible live-only selections use native viewer transforms. Mixed local/live groups have no shared transform. |

[Pointer and marquee](../crates/aurora-viewer/src/build/object_placer/selection.rs) · [Movement and scale](../crates/aurora-viewer/src/build/draft_gizmo/carry.rs) · [Precision controls](../crates/aurora-viewer/src/build/ui/draft_entries.rs)

<a id="place-direct"></a>

## Place

Place, Line, and Brush share the same transform fields. **Random rotation** sits below **Rotation**. **Random scale** and its range sit below **Scale**, followed by the X, Y, and Z dimensions. Lock a dimension to hold its current size in metres as the others change. Scale editing requires a verified, modifiable single root. Restore beside Offset clears the active source correction or the Line/Brush adjustment you are editing. The per-object correction applies to each chosen original across tools. Brush adds its stroke offset along its placement axis. Line adds its row offset in world Z. The X, Y and Z size fields share a row and display metres to two decimal places.

A short left click on a valid support places one copy and readies the next. Scene, Terrain, and Navmesh determine the support. **Upright** and **Follow slope** control orientation. Hold Shift or V and move vertically to change height, Ctrl and move horizontally to rotate, or Ctrl+Shift and move vertically for eligible uniform scale. Numeric fields provide precision. The L shortcut locks the current preview position. Brackets cycle the offered object. [Place input](../crates/aurora-viewer/src/app/placement_input.rs)

<a id="line-drawing-and-smooth-joins"></a>

## Line

With **Snap to lines** enabled, clicking a visible snap marker starts a new line at that exact point, including the endpoint of a just-finished line. Click a saved member away from a snap marker to edit its line. With snapping off, clicking a saved guide also reopens it. An explicitly opened line gives its editing handles priority. Click empty buildable space to start a line with the last chosen shape. The shape controls sit above **Offset**. The shape row’s **Find line…** menu opens a saved line by number, including one outside the view.

Each letter is a click. Repeating a letter means a fresh click inside the previous point’s visible snap zone. Hover previews the result. Repeating the start before the guide has any length adds nothing.

| Shape | My clicks | Result |
| --- | --- | --- |
| Straight | A → B | Saves a straight line at B and readies another. |
| Curve | A → B → B, or A → B → C | Repeat B to finish straight there. A distinct C finishes the basic curve with B as the bend handle. |
| Complex Curve | A → B → B | Saves a straight line. The next new guide is still Complex Curve. |
| Complex Curve | A → B → C → C | Saves the same basic curve and object positions as Curve A → B → C. |
| Complex Curve | A → B → C → D | Saves a curve with separate departure and approach handles. |
| Continuous | A → B → B, or A → B → C | Adds one straight or curved span and readies the next from its endpoint. Spacing continues through the join. |
| Continuous, between spans | Aim the next handle, or click the shared endpoint again | Near straight-through alignment, snaps to the previous span’s forward tangent (180° at the join). Moving away makes a corner. A fresh click on the shared endpoint or **Finish chain** finishes the chain. |

- Hold Shift or the placement-offset key and move vertically to adjust row height. Hold Ctrl and move horizontally to turn members around their own heading. Hold Ctrl+Shift and move vertically to scale eligible members. During the gesture the current guide point stays fixed. Releasing records the adjustment as one edit.
- Use a quick right-click or Ctrl+left-click in the viewport to remove the last unfinished point. In Continuous, this stops the chain, discards the unfinished span and keeps completed spans local. Left-click **Undo last point**, **Stop drawing** or **Finish chain** in the Line panel as appropriate. Both actions leave completed spans in the local draft.
- **Snap angle** offers Off, 90°, and 45°. The 45° setting also catches right angles. A connected endpoint supplies the reference direction, including a prior curve’s end tangent. A straight continuation can snap at 180° at the join. Curve handles can also snap turns relative to the preceding handle.
- **Snap length** offers multiples of the chosen increment, initially 1 m. **Snap previous** offers the exact length of the connected segment, even if it was drawn freehand. Straight measures between endpoints. A curve measures the path used by the object-spacing calculation. Angle and length can engage together. Move outside the narrow capture band for a freehand length.
- **Snap to lines** finds endpoints, junctions, and points along saved guides. Finishing near the last point takes precedence, followed by an exact path snap. Angle and length guides apply to the remaining free positioning.
- Switching between Straight, Curve, Complex Curve and Continuous preserves compatible pinned controls and the completed spans of an unfinished chain. A basic curve opened for editing can become a Complex Curve with the same path. Switching back before committing a new point or handle edit restores the prior controls. Changing the shape alone sends no placement to the simulator.
- The last explicitly chosen new-line shape is remembered. Opening a saved row temporarily uses its own shape. The next new guide uses the preferred shape.
- **Object spacing** has a slider and numeric entry, 0.25–256 m in 0.01 m increments along the path. **Face along line** follows the tangent. **Rotation** turns each object about that heading. **Side offset** and **Offset** move objects relative to their guide. Moving or rotating the whole line in Select also transforms the guide.
- Change the object, pack, randomization, LI limit, or geometry on a single editable row. Valid changes update it locally. **Finish edit** closes the edit and keeps the row local. Each member must still be local and unqueued. Existing older guides retain their supported editing behavior.
- New lines and finished Continuous chains are saved locally. Use **Make Live** to publish. The chain limit is 15 spans, the line limit is 128 objects, and a new independent line is ready immediately after completion.

[Drawing and snapping](../crates/aurora-viewer/src/build/arrange_line/interaction.rs) · [Line regressions](../crates/aurora-viewer/src/build/object_placer/line_tests.rs)

## Brush

A left click paints one dab. Drag with the left button to paint by distance traveled. A right click erases eligible brush placements and a right drag erases along its path. Releasing ends the operation. Plain right drag in Brush owns the stroke. Alt+left camera gestures remain available. Each local stroke is an Undo step. Erasing during Make Live withdraws matching brush placements still waiting to be sent. Submitted and published placements stay in the world. The eraser retains the existing local/live scope and only targets tracked brush placements.

Hold Shift and move vertically for height offset, Ctrl and move horizontally for minimum spacing, or Ctrl+Shift and move vertically for radius. The brush anchors the measurement gizmo at the contact. **Avoid crowding** starts on and checks nearby placements from earlier strokes, including restored local brush entries. **Prefer stable ground** starts on in Brush, Place and new lines. Saved lines retain their stored surface preference. With stable ground enabled, each candidate must pass the slope limit and find consistent support beneath the asset’s base. Uphill terrain and scene surfaces use the same angle limit. A Brush dab skips unsupported locations. A Line retains its guide for correction if any stop lacks support. Turn off stable ground for intentional thin or steep placements. [Brush input](../crates/aurora-viewer/src/build/arrange_brush.rs)

## Preparing an object's appearance

Cold previews wait for valid geometry, bounds, the original volume’s simulator texture entry and complete current material records. Known cosmetic texture UUIDs can stream after activation; sculpt pixels needed for geometry still gate it. Deliberate blank/tinted faces remain valid. A confirmed missing image uses Aurora’s normal missing-image appearance. Ambiguous Build 33 default-face records retain their verification requirement.

On a later session, Scene Builder first tries the saved appearance for an eligible original. Aurora can rebuild the preview from that description and its existing asset cache. A successful restore avoids a temporary sample. [Build 33](SCENE_BUILDER_33.md) covers warm starts and how to test them.

With Scene Builder open in local mode, choosing a source prioritizes its appearance while idle in Select. Choosing a folder also schedules eligible objects in the background, subject to the nested-folder setting and the resident cache budget. A verified existing world copy can supply a template. An appearance becomes ready after visible geometry reaches high detail, face assignments and material definitions are verified, and the observed linkset has settled. Base-color and auxiliary material textures can continue streaming after the sample is removed. Individual distant previews can use their ordinary display LOD. Changing packs or starting publication gives the new work priority. Up to eight temporary samples can be outstanding, including copies awaiting removal. Distinguishable originals can start while earlier samples are being identified, with measured LI or a 64 LI allowance reserved per unknown original. Insufficient parcel capacity or ambiguous identities reduce concurrency. The browser and the collapsed source row show current cache status. Hover an amber clock for the current stage and elapsed time. A new pack selection during Make Live is retained for automatic preparation when the operation allows it.

When a physical sample is needed, the target is directly above the avatar, normally 100 m. The available draw distance, selection reach and altitude headroom can reduce the height. If less than 32 m of separation is available, preparation waits. The overhead request uses a fixed point. A region may refuse a position in open air. If a region refuses overhead preparation, the viewer reports the failure and can continue with independent sources. A delayed or rejected sample retains its receipt for late replies. A distinguishable sibling may advance while it waits. Removal requires a verified sample identity. Other residents in range may see it. Ordinary rigid prims and meshes can share one cached linkset. Flexible prims use a static local appearance. An asset with rigged geometry or a mesh missing its authored High LOD shows a warning.

If a parcel-information request times out or an identified copy's appearance stalls, the browser retries the original up to twice after cleanup. Other pack members can prepare during the delay. A persistent failure keeps its reason in the browser. A request whose world copy could never be identified stops to avoid creating a second copy.

Object measurements are saved on this computer per account, grid and original inventory item. A returning draft can use the measured footprint and cost at the recorded dimensions while its appearance streams. See [Build 28](SCENE_BUILDER_28.md) for data fields, clearing the measurements, and live publication checks.

<a id="switching-tools-and-cancelling"></a>

## Camera, Cancel and keyboard

| When I press… | Result |
| --- | --- |
| Esc in Place | Discards the uncommitted preview or Place adjustment and returns to Select. |
| Esc while drawing or editing a line | Drops unfinished input and stays in Line. A saved row is deselected and keeps accepted local edits. A Continuous chain keeps its completed spans locally. Esc does not queue them. |
| Esc in idle Line | Returns to Select, retaining the preferred shape. An active popup or eyedropper takes its own Esc first. |
| Esc while moving a local selection or dragging a selection box | Cancels the active gesture and retains the selection. |
| Esc in idle Select after Alt-camming | Returns the camera to the avatar through the viewer’s usual Escape handling. An ordinary scene selection can stay selected. |
| Delete with the viewport active | Removes the explicitly selected editable line, a removable selected control point, or the selected local objects. Protected control points leave the line intact. One Undo restores a local deletion. A live-only selection uses the viewer’s permission checks and confirmation. |
| Alt+left-drag, Ctrl+Alt+left-drag, Ctrl+Shift+Alt+left-drag | Uses native camera zoom, orbit, or pan. Ordinary left-click belongs to the active local editing tool. |
| Ctrl+Z, Ctrl+Y or Ctrl+Shift+Z | Steps through eligible tool settings, line points, draft edits and selected group moves. Plain text fields own their usual editing shortcuts. |

## Local drafts, Make Live and Clear

Local gestures stay in the draft until an explicit **Make Live**. The footer groups parcel use/capacity, selected LI, draft count and cost, and a projected parcel total when all required measurements are available. **Clear draft** confirms its scope before removing unsent local placements in this region as an undoable edit. Unconfirmed publication records remain available through their recovery actions. Undo restores the cleared local entries. **Make Live** offers Selection or All when only part of the draft is selected. Make Live asks for confirmation before starting publication. Repeated objects can duplicate any of up to eight retained, verified world copies of the same inventory source. Sources can be reused in a later batch in the same regional session. For a first inventory copy, Scene Builder looks for received terrain or a world surface at the saved horizontal coordinates. It verifies the new root before applying the saved pose. An original-size draft can publish before its appearance finishes loading if it meets the land-impact rules. Publication gets priority over waiting background samples. With measured costs, sufficient capacity and distinguishable duplicate destinations, up to six submitted placements can share the same parcel. The first requested ready placement keeps its priority. For later work the scheduler can promote a source needed by repeated placements or another verified duplicate with a distinguishable destination and sufficient parcel capacity. Receipts continue to advance while earlier replies are outstanding. This includes eligible mixed batches. A slow placement keeps listening for confirmation while independent entries proceed. Unconfirmed submissions remain visible for review. Entries whose births would be ambiguous can stay local. Open the recovery control beside **Make Live** for the affected marker. A Build 25 submission can also show the initial terrain contact or the vertical range through a targeted object. Inspect the displayed locations before returning a missing copy to the draft. **Stop queue** leaves unsent entries local. The draft reopens for the same account, grid, and region. Appearances can reload, including by temporarily rezzing a sample on buildable land while local editing is active. [Publication and recovery](../crates/aurora-viewer/src/build/object_placer/publish.rs)

## Open decisions

- Whole-line reshaping after some or all members have gone live.
- Manually reordering links inside one pack and making that order drive cycling.
- A permanent local-versus-live appearance cue and a common transform for selections mixing live and local objects.

## Keeping this map current

For a change, record the gesture, observed result, desired result, and affected build. Keep proposed changes under Open decisions until implementation or an in-client observation establishes the behavior. See the [original design study](OBJECT_PLACER_DESIGN.md) and [historical client walkthrough](OBJECT_PLACER_CLIENT.md).

## Viewport strip and construction measurements

The four bottom tool buttons show their configured shortcuts as keycaps (initially **1 Select**, **2 Place**, **3 Line**, **4 Brush**). These keys are consumed before gestures only while Scene Builder owns the editing context. Chat, search, numeric fields, media, dialogs and shortcut capture keep their input. Switching tools cancels an unfinished line and retains its settings.

The strip keeps clear of the measured Stand up, Stop flying or Flycam panel, moving above it when the viewport is narrow. The active object has a three-second rotating preview. The up arrow keeps previews open; the down arrow closes them. Brush folder and multi-row pools show a scrollable thumbnail collection of the eligible originals. Thumbnail work reuses existing verified templates and never rezzes a sample for a picture.

Line gizmos display **1–2**, **2–3**, **3–4** construction distances in metres, including the tentative point. Each value is the straight 3D distance between its two control points. Curved placement and length snapping keep their existing arc-length calculations.
