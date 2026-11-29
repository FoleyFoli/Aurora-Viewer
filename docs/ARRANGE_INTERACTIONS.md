# Arrange interaction map

Start here for **Build → Arrange** on `feature/arrange`. A **local** object is a saved draft on this computer. A **live** object exists in the region. The planned tool names are **Select**, **Place**, **Line** and **Brush**. Build 21 labels Place **Direct**.

## What is in the build?

| Interaction | Build 21 today | Design status |
| --- | --- | --- |
| Open Arrange | Starts in **Direct/Ready**. Cancel enters Select. | **Requested** — open in **Select**, even with a remembered object. |
| Choose an object or folder | Select has search and an eyedropper. Placement tools also have a separate Packs browser. Search can take Brush back to Direct. | **Requested** — choose directly in Arrange’s folder tree and resume the same tool and edit. |
| Replace the hedge on a saved local line | Shift-click a member to reopen an editable line. Replacing its source updates that row on its existing guide. | **In 21** for saved lines. **Requested** — preserve that edit with the new tree and eyedropper. |
| Hover or click a line member in Select | Hover outlines the object. A plain click selects the member. Shift-click opens its editable line. | **Requested** — hover reveals the guide and a plain click selects the whole editable line. |
| Transform individual objects and line members together | The local gizmo excludes selections containing a line member. Editable lines use their own handles. | **Requested** — move, rotate or scale independent local objects and whole editable lines in one selection. |
| Finish a line or publish part of a local draft | A finished independent line readies another. Continuous readies a new chain on finish. Make Live with 20 of 50 local objects selected offers 20 or all 50. | **In 21.** An editable line requires every member to be local and unqueued. |

**Read by task** · [Later-build design](#planned-interactions-for-a-later-build) · [Choosing objects today](#picking-objects) · [Select](#select-and-transform) · [Place](#place-direct) · [Line](#line) · [Brush](#brush) · [Camera and keys](#camera-cancel-and-keyboard) · [Make Live and Clear](#local-drafts-make-live-and-clear) · [Open decisions](#open-decisions-and-older-ideas)

## Planned interactions for a later build

These are design decisions for a future build. Current behavior is documented below using the labels you can find in Build 21.

### Choosing objects and keeping the active tool

“Last tool” means the tool active immediately before using the tree or eyedropper. Opening Arrange starts in **Select**. Expanding or collapsing a folder only browses it. Choosing an eligible row sets the source immediately.

| When I choose an object or folder while using… | What should happen |
| --- | --- |
| **Select** | Stay in Select and keep the world selection. If a single editable line is the current edit target, update that line’s source. My next viewport click still selects. I choose **Place** explicitly when I want to place an object. |
| **Place** | Stay in Place. The next preview uses the new source. Clicking the tree places nothing in the world. |
| **Line**, with points already pinned | Stay in Line. Keep the points and current drawing step. Refresh the preview using the new source. |
| **Line**, while editing a saved line | Replace that line’s source in place. Keep its guide, handles, spacing, offsets and placement rules. Its members update, and I can continue the same edit. |
| **Brush** | Stay in Brush with my current Paint or Erase action and brush settings. In Paint, the next dab uses the new source. |

### Selecting and transforming a line

| When I… | What should happen |
| --- | --- |
| Hover an object in Select | Outline the object’s visible silhouette. If it belongs to an editable line, also show its guide from start to end. Moving the pointer away clears this hover preview and preserves the committed selection. |
| Click a standalone object or a member of an editable line | A standalone object selects individually. Clicking a line member selects its whole line as the edit target and keeps the guide visible. |
| Shift-add or Ctrl-remove by click or selection box | Treat an editable line as one selection item. Hitting any member adds or removes that line. Hitting several members of the same line still counts once. Independent objects can share the selection. |
| Move, rotate or scale that selection with the viewer gizmo | Apply the transform once to each independent object and each selected line, including its guide and members. Afterward, opening the line for editing shows its guide in the transformed position. |

For example, select a bench, then Shift-click two hedges belonging to the same curved row. A move takes the bench and the entire hedge row together. The curve moves once and remains editable. This rule applies to editable local lines. Publication and mixed local/live transforms are documented separately.

### Arrange panel and object tree

| Where | Planned interaction |
| --- | --- |
| Tool row | Show four directly selectable tools labeled **Select**, **Place**, **Line**, **Brush**. Use **object** throughout the new UI, including **Random Object** and **Object spacing**. |
| Upper-right actions | Put a larger, clearly visible **eyedropper** to the right of **Clear** and **Make Live**. Choosing a scene object follows the same tool and line-edit rules as the tree. |
| Inside Arrange | Show the folder hierarchy and object rows inline, with access to inventory objects and Arrange packs. The tree matches the Arrange window’s width. Drag its lower edge to give it more or less vertical space. |
| Tree highlights | Give the chosen folder or object a primary highlight. Selecting a folder gives its eligible objects a secondary highlight showing which can be used or cycled, respecting subfolder and eligibility settings. Give the **currently active object** its own distinct indicator so it remains identifiable within that set. |
| Immediately below the tree | Put two prominent **previous / next** arrows directly before **Random Object**. They cycle the active object within the selected set while preserving the selected folder and active tool. |
| Tree controls | Provide visible **New Folder** and **Delete** actions for the chosen Arrange folder or entry. Deleting a pack link affects that entry. The original inventory object and objects already placed in the world are separate. |
| Tool options | Group the controls for the selected tool together. Remove the visible **Lock position** toggle from the planned panel. The existing **L** shortcut is documented under Build 21. Its future is undecided. |

**Build 21 evidence.** “In 21” means the behavior is present in the [Build 21 source](https://github.com/FoleyFoli/Aurora-Viewer/commit/4316b87ac6bf77fc9cc43a721e8c75cd4fbc79fa). The references below support individual controls. Windows live-grid behavior remains unverified in this audit.

<a id="picking-assets"></a>

## Picking objects

| When I… | Build 21 does this |
| --- | --- |
| Choose **Direct**, **Line** or **Brush** in the Arrange panel | Leaves Select and activates that tool when available. Switching away from Line discards its unfinished guide. Saved rows stay in the draft. |
| Choose **Place in world…** on an eligible inventory object | Opens Arrange with that inventory source. |
| Use **Search my inventory** | Shows eligible matches with their inventory paths. Clicking a result confirms it. Cancel keeps the previous source. |
| Choose **Pick asset from scene** and click a world object | Uses a verified inventory original when available. A name/creator match asks me to choose, even for one candidate. With no match I can search. **Use selected object as source** does the same lookup for one selected world root. |
| Confirm a search or eyedropper result in Select | Changes the source and stays in Select. Confirmation clears the live-object selection and retains selected drafts. |
| Confirm a source while a placement tool is active | Inventory search or eyedropper keeps a local Line guide, including an unfinished one. In Brush these routes return to Direct/Ready. Confirming in **Packs** can keep Brush active. |
| Browse **Packs** | Click a row to highlight it. **Use selected folder or asset** confirms it. Pack arrows move between sibling packs, object arrows cycle eligible items, and **Open** / **Up** navigate folders. |
| Add, rename or remove pack entries | **Add Folder** creates a pack. **Add** or an inventory drop imports links, preserves useful subfolders and skips duplicates. The row menu supports rename, clipboard actions and delete. Editing an imported link leaves the inventory original in place. |
| Choose a pack with **Random Asset** off | Direct advances through eligible objects across placements. A Line or Brush operation repeats its displayed object. Picking one specific object repeats that object. |
| Enable **Random Asset** | Direct shuffles through eligible originals. Line and Brush use repeatable choices per slot. **Include assets from subfolders** expands the pool. |
| Set **Max object LI** or **Allow unmeasured objects** | A land-impact cap admits measured objects within the cap. With the cap off I can allow unmeasured objects. An unmeasured live placement requires at least 64 LI free. |

Sources are individually owned, copyable inventory objects or links to them. Coalesced items, Library items and Trash items are excluded. [Picker and eyedropper](../crates/aurora-viewer/src/build/arrange_sampler.rs) · [Packs and eligibility](../crates/aurora-viewer/src/build/object_placer_source.rs) · [Source panel](../crates/aurora-viewer/src/build/ui/placer.rs)

## Select and transform

| When I… | Build 21 does this |
| --- | --- |
| Hover, then click an object | Outlines its visible silhouette. A plain click selects the nearest eligible local instance or movable world linkset. A draft without a loaded appearance uses a marker. |
| Click empty space or drag a plain selection box | Empty space clears my selection. A box replaces it, using the viewer’s surrounding/intersecting preference. I can select local and live objects together. |
| Shift-click / Shift-drag, or Ctrl-click / Ctrl-drag | Shift adds and Ctrl removes. The modifier at mouse-down sets the operation. Shift-clicking an editable line member opens its line. Shift-boxing members adds them without opening it. |
| Grab a Move, Rotate or Stretch handle | Eligible local-only selections preview until release, then record one edit. Eligible live-only selections use the viewer’s native transforms. A mixed local/live selection has no shared gizmo. |
| Open **Edit transform** on one independent local object | Enter position, rotation or eligible scale, then **Save edit**. **Remove** deletes that draft entry. |
| Enable **Include shared objects I can move** | Selection can include other owners’ movable world linksets within reach and subject to selection filters. Stretch also requires edit permission. |
| Use the separate live-group **Move selection** or **Apply** controls | Can preview a formation with surface, slope, offset, rotation, scale or randomization. The carry/drop and Apply commit path is disabled in the local editor, including with automatic finalization on. Native gizmos remain available for eligible live selections. |

[Selection and native handles](../crates/aurora-viewer/src/build/object_placer/selection.rs) · [Local gizmo](../crates/aurora-viewer/src/build/draft_gizmo.rs) · [Group Apply](../crates/aurora-viewer/src/build/placement_group_history.rs)

## Place (Direct)

| When I… | Build 21 does this |
| --- | --- |
| Aim an active object at a valid surface and click | The preview follows my cursor. A short left press and release saves one copy and readies the next. **Start placing here** from a surface’s context menu supplies an aim point and waits for the placement click. |
| Change the target or orientation | **Scene** uses world surfaces or terrain, **Terrain** uses ground, and **Navmesh** requires a confirmed navigation surface. **Upright** offsets vertically. **Follow slope** aligns to the surface and offsets along its normal. |
| Hold Shift (or V) and move vertically | Adjusts height at the original contact without holding a mouse button. Release keeps the adjustment. Offset is remembered per inventory original. Set it to zero to clear it. |
| Hold Ctrl and move horizontally, or Ctrl+Shift and move vertically | Ctrl rotates. Ctrl+Shift scales an eligible, identified, modifiable single prim. Release keeps the adjustment. |
| Type a precision value or drag vertically on its field | Sets an exact offset, rotation or eligible scale/dimension. Drag farther from the press point for faster adjustment, return to that point to pause, or release to finish. Rotation and scale have reset controls. |
| Enable random rotation or scale | The current preview holds its chosen variation while I aim. The next placement can use a different variation. |
| Press **L**, **[** or **]** over the viewport | **L** locks or unlocks the preview’s world position. Placing releases the lock. Brackets choose the previous or next eligible pack object. These defaults and the alternate offset key are under **Preferences → Shortcuts → Arrange**. |

[Direct input](../crates/aurora-viewer/src/build/object_placer/direct.rs) · [Local placement](../crates/aurora-viewer/src/build/object_placer/draft_input.rs) · [Precision controls](../crates/aurora-viewer/src/build/ui/placer_precision.rs)

## Line

Choose **Line** with an eligible object to start a guide. A fresh session defaults to **Straight**, **2 m** spacing, **Face along line**, and both snap options on. If there is no eligible source but there are saved lines, Line can open a saved row. The pointer previews the next point. A short left click pins it.

| Shape | My clicks, in order | After the last click |
| --- | --- | --- |
| **Straight** | Start → end | Saves and readies a new Straight. |
| **Curve** | Start → bend handle → end | A third click inside the handle’s dead zone finishes straight. Move out to preview the bend, then click to finish. Readies a new Curve. |
| **Complex Curve** | Start → departure handle → approach handle → end | The two handles can form an S. Saves and readies a new Complex Curve. |
| **Continuous** | Start → bend → end, then bend → end for each additional span | Saves each complete span into the same local row. **Finish chain** drops an unfinished tail and readies a new chain. The 15th span also finishes the chain automatically. Either finish queues it if auto-finalizing. Esc during drawing leaves completed spans local and returns to Select. |

| When I… | Build 21 does this |
| --- | --- |
| Approach a saved line with **Snap to lines** on | Prefers endpoints, then junctions, then the nearest point along the path, including between objects on a curve. Turning it off frees the pointer from that guide. |
| Curve near a right angle with **Snap 90°** on | Squares the bend within 5° of perpendicular to its incoming leg. This toggle is independent of line snapping. An eligible path snap wins if both apply. |
| Choose **New line** or a different shape | Drops unfinished points and starts a fresh guide. Completed rows remain in **Saved lines**. An invalid finish keeps the current guide available to correct. Each member needs valid support and a row can hold up to 128 objects. |
| Shift-click a line member or pick its row in **Saved lines** | Opens an edit while **every member is local and unqueued**. Shift-click shows the member’s object. The row retains its saved object or pack rules. This shortcut also works from a placement tool. |
| Drag an endpoint or bend handle on a saved row | Previews the new shape and commits a valid change on release. Clicking another visible guide while editing can switch rows. |
| Use **Remove point** or Delete | Removes an eligible last point on an unfinished guide. Removing a later endpoint in a multi-span Continuous row removes its incoming span and handle. Finished Straight, Curve and Complex Curve retain their required points. **Delete line** removes an editable local row and its members. |
| Adjust **Asset spacing** | Slider or numeric input sets 0.25–256 m in 0.01 m steps, measured along the path. At 3 m spacing a 10 m row places at 0, 3, 6 and 9 m. Spacing continues across Continuous joins. |
| Change **Face along line** or **Rotation offset** | Face along line aligns the object’s local +X axis to the tangent. Turning it off gives the row a common base heading. Rotation offset adds up to 180° in either direction. |
| Change **Side offset**, **Height offset** or surface | Positive side offset is left looking from start to end. Height offsets members relative to their support. The guide stays in place. **Scene Surface** or **Terrain** chooses the support. |
| Replace the hedge, switch packs or change random/LI rules | Rebuilds this row on the same guide with its new source, randomization, subfolder and eligibility settings. If nothing qualifies, the saved row survives. Build 19/20 rows retain their realized objects but lack Build 21’s saved source rules. |

[Drawing and snapping](../crates/aurora-viewer/src/build/arrange_line/interaction.rs) · [Saved rows](../crates/aurora-viewer/src/build/arrange_line.rs) · [Line controls](../crates/aurora-viewer/src/build/ui/arrange_layout.rs) · [Spacing and geometry](../crates/aurora-viewer/src/build/arrange_line_geometry.rs)

## Brush

| When I… | Build 21 does this |
| --- | --- |
| Choose **Brush** | Opens in Paint with an eligible object. With only recorded brush placements available, opens in Erase. |
| Hover, press and drag in **Paint** | Hover previews the dab. Press stamps immediately. Holding still adds nothing. Dragging adds dabs by distance traveled. One uninterrupted stroke counts as one local Undo step. |
| Adjust **Radius**, **Min spacing** or **Samples per dab** | Radius sets the footprint (0.25–32 m), spacing the minimum candidate separation (0.25–16 m), and samples the attempts per dab (1–16). The first candidate is at the cursor. Support and spacing checks can reduce the actual count. Choose Scene Surface or Terrain. |
| Release a stroke or interrupt it | Release completes the stroke and queues it if automatic finalization is on. Cancel or camera interruption leaves already stamped objects local. |
| Right-click without modifiers, or select **Paint / Erase** | Toggles the brush action. Erase removes a local brush placement when its center or estimated foot lies inside the swept radius and within 0.55 m of the working surface plane. Direct placements, line members and live objects are excluded. A running publish queue blocks erasing. |

[Brush input and eraser](../crates/aurora-viewer/src/build/arrange_brush.rs) · [Brush controls](../crates/aurora-viewer/src/build/ui/arrange_brush.rs)

## Camera, Cancel and keyboard

| When I… | Build 21 does this |
| --- | --- |
| Alt+left-drag / Ctrl+Alt+left-drag / Ctrl+Shift+Alt+left-drag | Uses native camera zoom / orbit / pan. Releasing resumes editing. Line keeps pinned points. With camera **Object View** on, Select and local Line explicitly claim plain left-clicks. Direct and Brush lack that override. |
| Use the main **Cancel** or press Esc with Arrange focused | Clears selection and unfinished input, returns to Select and remembers the source. A popup can consume Esc first. During a captured Direct adjustment, the first Esc cancels the adjustment and returns to Direct/Ready. |
| Press Ctrl+Z / Ctrl+Y or Ctrl+Shift+Z | Undoes / redoes an eligible edit in the region’s local draft while publication is idle. Published objects follow the viewer’s world-edit paths. |
| Press Delete in the viewport | Line can remove an eligible selected point. In neutral Select the key does not delete local selections. Use **Edit transform → Remove** for one independent draft object. |

[Camera and modifier routing](../crates/aurora-viewer/src/app/placement_input.rs) · [Keyboard routing](../crates/aurora-viewer/src/build/ui/keyboard.rs) · [Default bindings](../crates/aurora-viewer/src/keybinds.rs)

## Local drafts, Make Live and Clear

**Finalize after edits** starts off. Valid placements save locally until you publish them.

| When I… | Build 21 does this |
| --- | --- |
| Use an object whose appearance is missing | Displays a marker while loading. Arrange can sample a known world object or temporarily rez one inventory copy on buildable land, capture its appearance and send the sample to Trash. This can happen with **Finalize after edits** off. Selecting the object again can retry a failed sample. |
| Turn **Finalize after edits** on | Queues future completed edits. A Direct placement, finished line or chain, committed saved-line change, or released brush stroke triggers publication. A changed local transform queues on gizmo release or **Save edit**. Editing a saved line can queue the whole row. Turning it on alone leaves existing drafts local. Turning it off leaves the current queue running. |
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
| Automatic Select → Place after choosing a source | **Superseded** | The current design keeps the tool that was active before choosing an object, including Select. |
| Editing a partially or fully live line | **Open** | Today its live members use normal world editing. Decide whether an original guide should support later whole-line edits after **Make Live**. |
| Distinguishing local from live at a glance | **Partial** | There is a local count and an unloaded appearance can show a marker. There is no general per-object indicator for a fully rendered draft in the minimal panel. The desired visual cue is still open. |
| Bottom preview toolbar and history steps | **Replaced** | Build 21 uses **Clear**, **Finalize after edits** and **Make Live**. Prepare Previews, Undo/Redo step buttons and the extra Close footer belong to the earlier UI. Keyboard Undo/Redo remains. |
| Two-click staging, right-drag camera and Shift-click toggle | **Earlier designs** | Normal local Direct saves on the first valid short click. Native Alt camera owns the camera chords. In Select, Shift adds and Ctrl removes. Older workshop instructions describe a staged simulator copy. |
| Older line guides and selection distribution | **Legacy** | Reopened Build 19 guides retain their add/insert-point, smoothing and fitted-endpoint behavior. **Distribute selection** belongs to the staged/live layout. Turning on Finalize in the local editor does not activate it. |
| Appearance-cache improvements | **Deferred** | The current priority is tool interaction. Local drafts persist inventory references and transforms. Appearance samples can reload on return. |
| Named shortcut profiles, automatic fence-end fitting and tree lean/clustering | **Discussed** | These have no current Arrange control. Individual Arrange shortcuts can already be rebound. |

## Keeping this map current

For a new design conversation, start with the status table. Record a requested change as **current gesture → observed result → requested result**. Mark unresolved alternatives **Open**. Move a rule to **In 21** or its successor only when the implementation is identifiable, citing the build and source, test or viewer observation. Record reports that disagree with the map alongside the relevant rule until reproduced. The [client walkthrough](OBJECT_PLACER_CLIENT.md) and [original prototype study](OBJECT_PLACER_DESIGN.md) provide historical detail.
