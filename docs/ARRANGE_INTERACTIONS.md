# Arrange interaction map

**Build 23 · feature/arrange.** A local object is a placement in this computer’s saved regional draft. A live object is in the region. Open **Build → Arrange** to start in **Select**. **Place**, **Line**, and **Brush** use the active inventory object shown between the arrows.

[Object browser](#picking-objects) · [Right-click](#viewport-right-click) · [Selection and transforms](#select-and-transform) · [Line](#line) · [Esc and camera](#camera-cancel-and-keyboard) · [Make Live](#local-drafts-make-live-and-clear) · [Open decisions](#open-decisions)

<a id="next-design-review"></a>
<a id="planned-interactions-for-a-later-build"></a>

The [Build 22 map and original Build 23 proposals](https://github.com/FoleyFoli/Aurora-Viewer/blob/31f66a6c0c07ef8d5a74091734026393ba0f0fb4/docs/ARRANGE_INTERACTIONS.md) preserve the earlier design decisions. The Windows kit includes a [hands-on walkthrough](../tools/arrange-windows/TRY.md).

<a id="picking-assets"></a>

The [Scene Builder 27 verification notes](SCENE_BUILDER_27.md) cover the rename, first-point snapping, drag release, and the preview and Make Live timing traces for the next kit.

## Picking objects

| When I… | Build 23 does this |
| --- | --- |
| Open the browser | Starts the Inventory branch collapsed. The selected row, eligible folder members, and active object have separate indicators. The active name sits between full-width navigation arrows. |
| Search or expand a folder | The search field shares the pinned header with folder and link actions. Search can find rows in collapsed branches and shows their paths. Typing, opening a branch, dragging a row, or opening a context menu leaves the current placement source alone. Choosing a result applies it. |
| Choose a folder, choose one object, or cycle the arrows | Keeps the active tool. With one editable line selected, an explicit source change updates that line. With a mixed selection, it sets the source for future placements. Arrows on a randomized line preserve already assigned objects. |
| Collapse or resize the browser | Collapse leaves a single active-object row above the arrows. Expanding restores the tree. A long expanded tree scrolls inside its own area. The settings underneath scroll separately. |
| Right-click a row and choose **Find original** | Opens Inventory at the original object or folder. A pack link leads to its target. |
| Drag inventory objects into a pack, or move a link between packs | Inventory → pack creates a link. Pack link → another pack moves the link. Moving onto its current folder does nothing. The browser accepts pack folders as destinations. Use **New Folder** and **Add from Inventory** to manage a pack. |
| Delete an ordinary Inventory row or folder | **Hide from Arrange** excludes that occurrence or subtree. Its original stays in Inventory. **Show hidden rows** and **Restore to Arrange** reverse the exclusion. A separate pack alias can still point to the same original. |
| Delete a pack link | **Remove link from pack** removes the link. A real object stored inside a pack gets **Hide from Arrange**. **Don’t ask again in Arrange** belongs to this browser. Inventory has its own confirmation preference. |
| Turn on **Random Object**, **Include objects from subfolders**, or edit the LI rules | Place can shuffle eligible originals. Line and Brush make repeatable choices per slot. **Max object LI** limits measured objects. With the cap off, **Allow unmeasured objects** admits unknowns under the existing land-capacity rules. |

**Eyedropper.** Arm the dropper and aim at an object. A local preview or placeholder supplies the inventory original recorded for that individual placement, including one member of a randomized line. A live target uses a verified original or offers inventory matches for confirmation. Esc leaves the previous source and edit intact. Routine preparation messages stay out of the object browser. Development builds provide timestamped **Arrange debug history**.

[Browser and pack actions](../crates/aurora-viewer/src/build/ui/browser_commands.rs) · [Eligibility and exclusions](../crates/aurora-viewer/src/build/object_placer_source.rs) · [Sampler](../crates/aurora-viewer/src/build/arrange_sampler.rs)

<a id="viewport-delete-and-scale"></a>

## Viewport right-click

| Where I click | Selection and available actions |
| --- | --- |
| A local preview or its marker in Select, Place, or idle Line | Opens a compact menu for its actual draft ID. Right-clicking outside the current selection selects that object or its whole editable line. Right-clicking a selected member keeps the group. The header counts local objects, live objects, and selected lines. |
| A local-only selection | **Move selection**, **Make Live**, **Delete selection (count)**, and **Deselect** act on the captured selection. One editable line also offers **Edit line**. **Find original** opens Inventory at the clicked member’s source. Make Live uses the same confirmation as the panel. |
| A selected member of a combined local/live group | Shows the two counts. Combined deletion is disabled. Deselect or choose a local-only or live-only selection. Local Undo can restore local placements. Simulator deletions use the viewer’s normal permission and confirmation path. |
| A live-only group | Right-click a selected member for the regular world menu, including permission-checked Delete selection with the captured count. Other world actions keep their usual target. A single live object uses the ordinary Delete command. In Brush, an ordinary right-click retains the Paint/Erase shortcut. |

Deleting a local row removes its guide and all its members once. A bench plus six hedge members is seven local objects and one line. One Undo restores all seven and the guide. An unfinished line keeps its pins when right-clicking a local preview. A marker awaiting simulator confirmation intercepts the click so it cannot open the menu of an object behind it. Selection changes, a stale region, an incomplete row, or a queued object block the local delete. [Menu actions](../crates/aurora-viewer/src/app/arrange_menu.rs) · [Scope and picking](../crates/aurora-viewer/src/build/object_placer/selection_menu.rs) · [Local journal](../crates/aurora-viewer/src/build/local_draft.rs)

## Select and transform

| When I… | Build 23 does this |
| --- | --- |
| Hover, then click an object | Outlines the object. A local line member also shows its guide and selects the whole editable row. Clicking an object keeps it stationary. |
| Click empty ground or sky | With an eligible browser object, clears scene selection and arms Place. That click is consumed. The first copy needs a separate valid placement click. With no eligible source, clears selection and stays in Select. |
| Drag from empty space, Shift-click/drag, or Ctrl-click/drag | Plain drag replaces the selection. Shift adds and Ctrl removes. The box previews changes while dragging, including the full eligible line. The operation is set at mouse-down. |
| Drag a selected local object, or choose **Move selection** | Body drag picks up the current formation past the drag threshold and drops on release. **Move selection** gives hands-free aiming and click-to-drop. Esc restores the starting poses. A line’s guide travels with its objects. |
| Adjust the moving selection | Shift or the offset shortcut (default V) changes height, Ctrl turns it, and Ctrl+Shift changes eligible uniform scale. Move over uneven ground preserves relative spacing and heights. Uniform scale deliberately changes sizes and spacing about the group pivot. |
| Inspect a local selection | One independent object exposes placement transforms and numeric editing. A group exposes common height, rotation, and scale adjustments, including mixed starting values. One selected line exposes its saved source, spacing, and object offsets. Choose **Line** or **Edit line** to reshape its handles. |
| Hold Ctrl+Shift in idle Select | Shows the native Stretch gizmo when the selection qualifies. Drag a handle to scale. Eligible live-only selections use native viewer transforms. Mixed local/live groups have no shared transform. |

[Pointer and marquee](../crates/aurora-viewer/src/build/object_placer/selection.rs) · [Movement and scale](../crates/aurora-viewer/src/build/draft_gizmo/carry.rs) · [Precision controls](../crates/aurora-viewer/src/build/ui/draft_entries.rs)

<a id="place-direct"></a>

## Place

A short left click on a valid support places one copy and readies the next. Scene, Terrain, and Navmesh determine the support. **Upright** and **Follow slope** control orientation. Hold Shift or V and move vertically to change height, Ctrl and move horizontally to rotate, or Ctrl+Shift and move vertically for eligible uniform scale. Numeric fields provide precision. The L shortcut locks the current preview position. Brackets cycle the offered object. [Place input](../crates/aurora-viewer/src/app/placement_input.rs)

<a id="line-drawing-and-smooth-joins"></a>

## Line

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

- **Angle snap** provides the 90° bend and 180° continuation guides. **Snap to lines** independently finds endpoints, junctions, and positions along existing guides. A finish near the last point has priority, then a path snap, then angle assistance.
- The last explicitly chosen new-line shape is remembered. Opening a saved row temporarily uses its own shape. The next new guide uses the preferred shape.
- **Object spacing** has a slider and numeric entry, 0.25–256 m in 0.01 m increments along the path. **Face along line** follows the tangent. **Rotation offset** turns each object about that heading. **Side offset** and **Height offset** move objects relative to their guide. Moving or rotating the whole line in Select also transforms the guide.
- Change the object, pack, randomization, LI limit, or geometry on a single editable row. Valid changes update it locally. **Finish edit** closes the edit and queues a changed row once when automatic finalization is on. Each member must still be local and unqueued. Existing older guides retain their supported editing behavior.
- New lines and finished Continuous chains obey **Finalize after edits** at completion. The chain limit is 15 spans, the line limit is 128 objects, and a new independent line is ready immediately after completion.

[Drawing and snapping](../crates/aurora-viewer/src/build/arrange_line/interaction.rs) · [Line regressions](../crates/aurora-viewer/src/build/object_placer/line_tests.rs)

## Brush

Paint starts on press, adds dabs by distance traveled, and completes on release as one local Undo step. Radius, minimum spacing, samples per dab, and target surface control the stroke. Right-click toggles Paint/Erase. Erase acts on eligible local brush placements. Interrupting a stroke leaves stamped objects local. Changing folders or using the eyedropper preserves Brush and its current action. [Brush input](../crates/aurora-viewer/src/build/arrange_brush.rs)

<a id="switching-tools-and-cancelling"></a>

## Camera, Cancel and keyboard

| When I press… | Result |
| --- | --- |
| Esc in Place | Discards the uncommitted preview or Place adjustment and returns to Select. |
| Esc while drawing or editing a line | Drops unfinished input and stays in Line. A saved row is deselected and keeps accepted local edits. A Continuous chain keeps its completed spans locally. Esc does not queue them. |
| Esc in idle Line | Returns to Select, retaining the preferred shape. An active popup or eyedropper takes its own Esc first. |
| Esc while moving a local selection or dragging a selection box | Cancels the active gesture and retains the selection. |
| Alt+left-drag, Ctrl+Alt+left-drag, Ctrl+Shift+Alt+left-drag | Uses native camera zoom, orbit, or pan. Ordinary left-click belongs to the active local editing tool. |
| Ctrl+Z, Ctrl+Y or Ctrl+Shift+Z | Undoes or redoes an eligible regional draft edit while publication is idle. The viewport Delete key in Line retains its point-removal behavior. |

## Local drafts, Make Live and Clear

**Finalize after edits** starts off. **Clear** clears local placements in this region as an undoable edit. **Make Live** offers Selection or All when only part of the draft is selected. With automatic finalization off it asks for confirmation. Repeated objects can duplicate a confirmed matching world root after the initial inventory rez. An uncertain acknowledgment pauses the queue for review. **Stop queue** leaves unsent entries local. The draft reopens for the same account, grid, and region. Appearances can reload, including by temporarily rezzing a sample on buildable land while local editing is active. [Publication and recovery](../crates/aurora-viewer/src/build/object_placer/publish.rs)

## Open decisions

- Whole-line reshaping after some or all members have gone live.
- Manually reordering links inside one pack and making that order drive cycling.
- A permanent local-versus-live appearance cue and a common transform for selections mixing live and local objects.

## Keeping this map current

For a change, record the gesture, observed result, desired result, and affected build. Keep proposed changes under Open decisions until implementation or an in-client observation establishes the behavior. See the [original design study](OBJECT_PLACER_DESIGN.md) and [historical client walkthrough](OBJECT_PLACER_CLIENT.md).
