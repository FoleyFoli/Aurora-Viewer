# Arrange interaction map

**Build 22 · feature/arrange**. A local object belongs to this computer’s saved regional draft. A live object exists in the region. The tools are **Select**, **Place**, **Line** and **Brush**. For the previous behavior, see the [Build 21 interaction map](https://github.com/FoleyFoli/Aurora-Viewer/blob/51167f193cde6e818a92cda2bb8c1b4c2930f602/docs/ARRANGE_INTERACTIONS.md).

## What changed in Build 22

| When I… | What the editor does |
| --- | --- |
| Open Arrange | Starts in **Select**, even with a remembered object. Choose **Place** when ready for the next viewport click to place a copy. |
| Choose an object or folder in the inline tree | Keeps the tool and edits already under way. The chosen row, eligible objects in the folder and currently active object have separate indicators. The arrows below the tree cycle the active object. |
| Browse or manage folders | A disclosure arrow opens or closes a branch without choosing it. Resize the tree vertically. New Folder and Delete act on the Arrange collection. Its inventory links refer to the original objects. The larger scene eyedropper sits beside Clear and Make Live. |
| Click a hedge on an editable local line | Hover shows the object outline and guide. Click selects the whole line. Replace its object or adjust spacing here. Select uses the whole-line gizmo. Choose **Line** to drag the curve’s own handles on the same guide. |
| Shift-select a bench and two hedges from the same line | The selection contains a bench and one line. Move or rotate the group once, including the guide. Stretch requires eligible objects. Changing a line endpoint instead uses its spacing rule and can change its count. A mixed selection can change the source for future placement without replacing all selected objects. |
| Turn on **Finalize after edits** and try two objects on an existing line | Each valid change updates the local row. **Finish edit** submits the changed row once. Leaving the edit early keeps valid draft changes local. New independent lines still finish on the final point, continuous lines on chain completion and brush strokes on release. |
| Choose **Make Live** with a whole line selected | Each member counts once. Where only part of the draft is selected, the confirmation offers that selection or all local objects. Publishing any member ends whole-line editing for that row. |

<a id="planned-interactions-for-a-later-build"></a>

The default **Offline Demo.cmd** workshop opens the same editor with a session-only draft and synthetic inventory.

**Find a gesture** · [Object tree](#picking-objects) · [Select](#select-and-transform) · [Place](#place-direct) · [Line](#line) · [Brush](#brush) · [Camera](#camera-cancel-and-keyboard) · [Make Live](#local-drafts-make-live-and-clear) · [Open decisions](#open-decisions-and-older-ideas)

<a id="picking-assets"></a>

## Picking objects

| When I… | Build 22 does this |
| --- | --- |
| Choose **Place**, **Line** or **Brush** in the Arrange panel | Leaves Select and activates that tool when available. Switching away from Line discards its unfinished guide. Saved rows stay in the draft. |
| Choose **Place in world…** on an eligible inventory object | Opens Arrange with that inventory source. |
| Use **Search my inventory** | Shows eligible matches with their inventory paths. Clicking a result confirms it. Cancel keeps the previous source. |
| Choose **Pick object from scene** and click a world object | Uses a verified inventory original when available. A name/creator match asks me to choose, even for one candidate. With no match I can search. **Use selected object as source** does the same lookup for one selected world root. |
| Confirm a search or eyedropper result in Select | Keeps Select and the current selection. When one editable local line is selected, the source updates that row. With a mixed selection, it updates the placement source. |
| Confirm a source while a placement tool is active | The tree, inventory search and eyedropper preserve the current tool. Line keeps its pins or selected saved guide. Brush keeps Paint or Erase and its settings. |
| Browse folders | Expand a folder with its disclosure arrow. Clicking its row selects the folder immediately. The two arrows below the tree cycle objects in the chosen set. Cycling an indicator in a randomized line preserves its existing assignments. |
| Add, rename or remove pack entries | **Add Folder** creates a pack. **Add** or an inventory drop imports links, preserves useful subfolders and skips duplicates. The row menu supports rename, clipboard actions and delete. Editing an imported link leaves the inventory original in place. |
| Choose a pack with **Random Object** off | Place advances through eligible objects across placements. A Line or Brush operation repeats its displayed object. Picking one specific object repeats that object. |
| Enable **Random Object** | Place shuffles through eligible originals. Line and Brush use repeatable choices per slot. **Include objects from subfolders** expands the pool. |
| Set **Max object LI** or **Allow unmeasured objects** | A land-impact cap admits measured objects within the cap. With the cap off I can allow unmeasured objects. An unmeasured live placement requires at least 64 LI free. |

Sources are individually owned, copyable inventory objects or links to them. Coalesced items, Library items and Trash items are excluded. [Picker and eyedropper](../crates/aurora-viewer/src/build/arrange_sampler.rs) · [Packs and eligibility](../crates/aurora-viewer/src/build/object_placer_source.rs) · [Source panel](../crates/aurora-viewer/src/build/ui/placer.rs)

## Select and transform

| When I… | Build 22 does this |
| --- | --- |
| Hover, then click an object | Outlines its visible silhouette. Hovering a local line member also shows the guide. Click selects that whole editable line, an independent local object, or a movable world linkset. A draft without a loaded appearance uses a marker. |
| Click empty space or drag a plain selection box | Empty space clears my selection. A box replaces it, using the viewer’s surrounding/intersecting preference. I can select local and live objects together. |
| Shift-click / Shift-drag, or Ctrl-click / Ctrl-drag | Shift adds and Ctrl removes. The modifier at mouse-down sets the operation. A click on a member selects the whole editable line. Shift adds it once and Ctrl removes it as a unit, including with a box. |
| Grab a Move, Rotate or Stretch handle | Eligible local-only selections preview until release, then record one edit. Eligible live-only selections use the viewer’s native transforms. A mixed local/live selection has no shared gizmo. |
| Open **Edit transform** on one independent local object | Enter position, rotation or eligible scale, then **Save edit**. **Remove** deletes that draft entry. |
| Enable **Include shared objects I can move** | Selection can include other owners’ movable world linksets within reach and subject to selection filters. Stretch also requires edit permission. |
| Use the separate live-group **Move selection** or **Apply** controls | Can preview a formation with surface, slope, offset, rotation, scale or randomization. The carry/drop and Apply commit path is disabled in the local editor, including with automatic finalization on. Native gizmos remain available for eligible live selections. |

[Selection and native handles](../crates/aurora-viewer/src/build/object_placer/selection.rs) · [Local gizmo](../crates/aurora-viewer/src/build/draft_gizmo.rs) · [Group Apply](../crates/aurora-viewer/src/build/placement_group_history.rs)

<a id="place-direct"></a>

## Place

| When I… | Build 22 does this |
| --- | --- |
| Aim an active object at a valid surface and click | The preview follows my cursor. A short left press and release saves one copy and readies the next. **Start placing here** from a surface’s context menu supplies an aim point and waits for the placement click. |
| Change the target or orientation | **Scene** uses world surfaces or terrain, **Terrain** uses ground, and **Navmesh** requires a confirmed navigation surface. **Upright** offsets vertically. **Follow slope** aligns to the surface and offsets along its normal. |
| Hold Shift (or V) and move vertically | Adjusts height at the original contact without holding a mouse button. Release keeps the adjustment. Offset is remembered per inventory original. Set it to zero to clear it. |
| Hold Ctrl and move horizontally, or Ctrl+Shift and move vertically | Ctrl rotates. Ctrl+Shift scales an eligible, identified, modifiable single prim. Release keeps the adjustment. |
| Type a precision value or drag vertically on its field | Sets an exact offset, rotation or eligible scale/dimension. Drag farther from the press point for faster adjustment, return to that point to pause, or release to finish. Rotation and scale have reset controls. |
| Enable random rotation or scale | The current preview holds its chosen variation while I aim. The next placement can use a different variation. |
| Press **L**, **[** or **]** over the viewport | The **L** shortcut locks or unlocks the preview’s world position. Placing releases the lock. Brackets choose the previous or next eligible pack object. These defaults and the alternate offset key are under **Preferences → Shortcuts → Arrange**. |

[Direct input](../crates/aurora-viewer/src/build/object_placer/direct.rs) · [Local placement](../crates/aurora-viewer/src/build/object_placer/draft_input.rs) · [Precision controls](../crates/aurora-viewer/src/build/ui/placer_precision.rs)

## Line

Choose **Line** with an eligible object to start a guide. A fresh session defaults to **Straight**, **2 m** spacing, **Face along line**, and both snap options on. If there is no eligible source but there are saved lines, Line can open a saved row. The pointer previews the next point. A short left click pins it.

| Shape | My clicks, in order | After the last click |
| --- | --- | --- |
| **Straight** | Start → end | Saves and readies a new Straight. |
| **Curve** | Start → bend handle → end | A third click inside the handle’s dead zone finishes straight. Move out to preview the bend, then click to finish. Readies a new Curve. |
| **Complex Curve** | Start → departure handle → approach handle → end | The two handles can form an S. Saves and readies a new Complex Curve. |
| **Continuous** | Start → bend → end, then bend → end for each additional span | Saves each complete span into the same local row. **Finish chain** drops an unfinished tail and readies a new chain. The 15th span also finishes the chain automatically. Either finish queues it if auto-finalizing. Esc during drawing leaves completed spans local and returns to Select. |

| When I… | Build 22 does this |
| --- | --- |
| Approach a saved line with **Snap to lines** on | Prefers endpoints, then junctions, then the nearest point along the path, including between objects on a curve. Turning it off frees the pointer from that guide. |
| Curve near a right angle with **Snap 90°** on | Squares the bend within 5° of perpendicular to its incoming leg. This toggle is independent of line snapping. An eligible path snap wins if both apply. |
| Choose **New line** or a different shape | Drops unfinished points and starts a fresh guide. Completed rows remain in **Saved lines**. An invalid finish keeps the current guide available to correct. Each member needs valid support and a row can hold up to 128 objects. |
| Click a member in Select, Shift-click one from placement, or choose its row in **Saved lines** | Opens an edit while **every member is local and unqueued**. The panel identifies the row being edited. The row retains its saved object or pack rules. This shortcut also works from a placement tool. |
| Drag an endpoint or bend handle on a saved row | Previews the new shape and saves a valid local change on release. **Finish edit** closes a saved-line edit and, if automatic finalization is on, submits its changed row. Clicking another visible guide while editing can switch rows. |
| Use **Remove point** or Delete | Removes an eligible last point on an unfinished guide. Removing a later endpoint in a multi-span Continuous row removes its incoming span and handle. Finished Straight, Curve and Complex Curve retain their required points. **Delete line** removes an editable local row and its members. |
| Adjust **Object spacing** | Slider or numeric input sets 0.25–256 m in 0.01 m steps, measured along the path. At 3 m spacing a 10 m row places at 0, 3, 6 and 9 m. Spacing continues across Continuous joins. |
| Change **Face along line** or **Rotation offset** | Face along line aligns the object’s local +X axis to the tangent. Turning it off gives the row a common base heading. Rotation offset adds up to 180° in either direction. |
| Change **Side offset**, **Height offset** or surface | Positive side offset is left looking from start to end. Height offsets members relative to their support. The guide stays in place. **Scene Surface** or **Terrain** chooses the support. |
| Replace the hedge, switch packs or change random/LI rules | Rebuilds this row on the same guide with its new source, randomization, subfolder and eligibility settings. If nothing qualifies, the saved row survives. Build 19/20 rows retain their realized objects but lack saved source rules introduced in Build 21. |

[Drawing and snapping](../crates/aurora-viewer/src/build/arrange_line/interaction.rs) · [Saved rows](../crates/aurora-viewer/src/build/arrange_line.rs) · [Line controls](../crates/aurora-viewer/src/build/ui/arrange_layout.rs) · [Spacing and geometry](../crates/aurora-viewer/src/build/arrange_line_geometry.rs)

## Brush

| When I… | Build 22 does this |
| --- | --- |
| Choose **Brush** | Opens in Paint with an eligible object. With only recorded brush placements available, opens in Erase. |
| Hover, press and drag in **Paint** | Hover previews the dab. Press stamps immediately. Holding still adds nothing. Dragging adds dabs by distance traveled. One uninterrupted stroke counts as one local Undo step. |
| Adjust **Radius**, **Min spacing** or **Samples per dab** | Radius sets the footprint (0.25–32 m), spacing the minimum candidate separation (0.25–16 m), and samples the attempts per dab (1–16). The first candidate is at the cursor. Support and spacing checks can reduce the actual count. Choose Scene Surface or Terrain. |
| Release a stroke or interrupt it | Release completes the stroke and queues it if automatic finalization is on. Cancel or camera interruption leaves already stamped objects local. |
| Right-click without modifiers, or select **Paint / Erase** | Toggles the brush action. Erase removes a local brush placement when its center or estimated foot lies inside the swept radius and within 0.55 m of the working surface plane. Place placements, line members and live objects are excluded. A running publish queue blocks erasing. |

[Brush input and eraser](../crates/aurora-viewer/src/build/arrange_brush.rs) · [Brush controls](../crates/aurora-viewer/src/build/ui/arrange_brush.rs)

## Camera, Cancel and keyboard

| When I… | Build 22 does this |
| --- | --- |
| Alt+left-drag / Ctrl+Alt+left-drag / Ctrl+Shift+Alt+left-drag | Uses native camera zoom / orbit / pan. Releasing resumes editing. Line keeps pinned points. With camera **Object View** on, all four local tools claim ordinary left-clicks. |
| Use the main **Cancel** or press Esc with Arrange focused | Clears selection and unfinished input, returns to Select and remembers the source. A popup can consume Esc first. During a captured Place adjustment, the first Esc cancels the adjustment and returns to Place. |
| Press Ctrl+Z / Ctrl+Y or Ctrl+Shift+Z | Undoes / redoes an eligible edit in the region’s local draft while publication is idle. Published objects follow the viewer’s world-edit paths. |
| Press Delete in the viewport | Line can remove an eligible selected point. In neutral Select the key does not delete local selections. Use **Edit transform → Remove** for one independent draft object. |

[Camera and modifier routing](../crates/aurora-viewer/src/app/placement_input.rs) · [Keyboard routing](../crates/aurora-viewer/src/build/ui/keyboard.rs) · [Default bindings](../crates/aurora-viewer/src/keybinds.rs)

## Local drafts, Make Live and Clear

**Finalize after edits** starts off. Valid placements save locally until you publish them.

| When I… | Build 22 does this |
| --- | --- |
| Use an object whose appearance is missing | Displays a marker while loading. Arrange can sample a known world object or temporarily rez one inventory copy on buildable land, capture its appearance and send the sample to Trash. This can happen with **Finalize after edits** off. Selecting the object again can retry a failed sample. |
| Turn **Finalize after edits** on | Queues future completed edits. A Place click, finished new line or chain, or released brush stroke can trigger publication. A saved-line edit queues its changed row on **Finish edit**. Eligible independent transforms queue on gizmo release or **Save edit**. Turning it on alone leaves existing drafts local. Turning it off leaves the current queue running. |
| Click **Make Live** | A partial local selection always offers **Selection** or **All**, with counts. Live selections do not count. Without a partial selection, the scope is all local entries. With auto-finalize off, confirmation is required. The prompt keeps the IDs captured when opened. |
| Publish repeated copies of one object | Rezzes an inventory copy as needed, then duplicates a confirmed matching world root when eligible. A missing acknowledgment pauses publication to avoid sending a second copy. |
| Click **Stop queue** | Unsent entries stay local. An already-submitted request can finish. After any uncertain result is resolved, **Make Live** can submit the remaining work. |
| Click **Clear** with any selection | Immediately clears **all local entries in this region** as one undoable edit and returns to Select. Already-submitted requests can finish. Live objects remain in the world. |
| See **Review unconfirmed** | Check the indicated position and tick **I checked this position in the region**. **Found · Clear marker** dismisses the local record. **Missing · Return to draft** makes it eligible for a later Make Live. |
| Leave the region, return or restart | The draft reopens for the same account, grid and region on this computer. Pending publication does not restart automatically. Changing regions resets automatic finalization to off. Appearances may reload from markers. **Reopen draft** is offered after a draft read/write failure. |

[Make Live and confirmation](../crates/aurora-viewer/src/build/ui/make_live.rs) · [Draft edit and recovery controls](../crates/aurora-viewer/src/build/ui/draft_entries.rs) · [Publication tests](../crates/aurora-viewer/src/build/object_placer/publish_tests.rs) · [Local journal](../crates/aurora-viewer/src/build/local_draft.rs)

## Open decisions and older ideas

| Topic | Status | What to carry into the next design discussion |
| --- | --- | --- |
| Automatic Select → Place after choosing a source | **Superseded** | Build 22 keeps the tool that was active before choosing an object, including Select. |
| Editing a partially or fully live line | **Open** | Today its live members use normal world editing. Decide whether an original guide should support later whole-line edits after **Make Live**. |
| Distinguishing local from live at a glance | **Partial** | There is a local count and an unloaded appearance can show a marker. There is no general per-object indicator for a fully rendered draft in the minimal panel. The desired visual cue is still open. |
| Bottom preview toolbar and history steps | **Replaced** | Build 21 uses **Clear**, **Finalize after edits** and **Make Live**. Prepare Previews, Undo/Redo step buttons and the extra Close footer belong to the earlier UI. Keyboard Undo/Redo remains. |
| Two-click staging, right-drag camera and Shift-click toggle | **Earlier designs** | Normal local Place saves on the first valid short click. Native Alt camera owns the camera chords. In Select, Shift adds and Ctrl removes. Older workshop instructions describe a staged simulator copy. |
| Older line guides and selection distribution | **Legacy** | Reopened Build 19 guides retain their add/insert-point, smoothing and fitted-endpoint behavior. **Distribute selection** belongs to the staged/live layout. Turning on Finalize in the local editor does not activate it. |
| Appearance-cache improvements | **Deferred** | The current priority is tool interaction. Local drafts persist inventory references and transforms. Appearance samples can reload on return. |
| Named shortcut profiles, automatic fence-end fitting and tree lean/clustering | **Discussed** | These have no current Arrange control. Individual Arrange shortcuts can already be rebound. |

## Keeping this map current

For a new design conversation, start with the Build 22 table. Record a requested change as **current gesture → observed result → requested result**. Mark unresolved alternatives **Open**. Mark a rule implemented only when the implementation is identifiable. Cite the build and source, test or viewer observation. Record reports that disagree with the map alongside the relevant rule until reproduced. The [client walkthrough](OBJECT_PLACER_CLIENT.md) and [original prototype study](OBJECT_PLACER_DESIGN.md) provide historical detail.
