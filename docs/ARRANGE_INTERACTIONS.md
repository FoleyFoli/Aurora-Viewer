# Arrange interaction map

**Build 22 · feature/arrange**. A local object belongs to this computer’s saved regional draft. A live object exists in the region. The tools are **Select**, **Place**, **Line** and **Brush**. [Next design review](#next-design-review) records proposed changes. The Build 22 tables describe the shipped client. See also the [Build 21 interaction map](https://github.com/FoleyFoli/Aurora-Viewer/blob/51167f193cde6e818a92cda2bb8c1b4c2930f602/docs/ARRANGE_INTERACTIONS.md).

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

## Next design review

**Proposed after Build 22.** The tables below record requested behavior. Where a gesture, default, or scope still needs a decision, the recommendation is identified explicitly.

### Line drawing and smooth joins

Each letter below is one click. A repeated letter means a fresh click within the visible snap zone of the **last point placed**. Hovering there only previews the result. Clicking the start twice, before the line has any length, leaves the start in place.

| Selected shape | My clicks | Proposed result |
| --- | --- | --- |
| Straight | A → B | Finish a straight line at B. |
| Curve | A → B → B, or A → B → C | The repeat finishes straight at B. A distinct C finishes the basic curve at C with B as its bend handle. |
| Complex Curve | A → B → B | Finish straight at B. Stay in Complex Curve for the next line. |
| Complex Curve | A → B → C → C | Finish at C with exactly the same guide and object positions as Curve A → B → C. The preview must show that simpler curve before the finishing click. |
| Complex Curve | A → B → C → D | Finish the full curve with two independent handles, B and C. |
| Continuous | A → B → B, or A → B → C | Add one straight or basic curved span. Its endpoint is the start of the next span. Keep spacing continuous across the join and count any object at the join once. |
| Continuous, between completed spans | Click away to start the next handle, or choose **Finish chain** | Continue the same row or finish it as a single line. **Suggested shortcut:** a fresh click on the shared endpoint before placing another handle also finishes the chain. Finishing explicitly can auto-finalize the completed row once. |

| When I… | Proposed response |
| --- | --- |
| Aim the first handle of a new Continuous span | Near a straight-through join, snap the handle along the **forward tangent** at the previous endpoint. The two handles lie on opposite sides of the join (180°). Slide along the guide to change the next bend’s reach, or move outside the snap zone to make a corner. A straight incoming span uses its direction of travel. |
| Approach competing snap targets | **Recommended:** the last point’s finish zone wins, then an eligible existing endpoint or path, then angle assistance. Show the winning guide at the cursor. For 180°, use the horizontal heading and retain the chosen surface elevation, as for 90°. Omit the tangent cue when the incoming span has no usable horizontal direction. A single **Angle snap** toggle can cover 90° bends and 180° joins, independently of **Snap to lines**. |
| Leave Line with Curve selected and later return | Start the next new line in **Curve**. Remember the last explicitly chosen drawing shape. Opening a saved Complex Curve uses its own shape for that edit. On finishing or deselecting it, restore the preferred new-line shape. **Recommended:** persist this preference across viewer restarts, with Straight as the first-use default. |
| Start drawing or use Alt camera | Indicate the next point and active snap directly on the guide. Remove the persistent “Click to set the start point” and “Hold Alt and left-drag to move the camera” text from the normal Line UI. Keep gesture help available on demand. |

### Switching tools and cancelling

| Where I am | What I do | Proposed result |
| --- | --- | --- |
| Select, with an eligible object active in the browser | Short, unmodified left-click on empty ground or sky | Clear the scene selection and enter **Place** with the displayed browser object. Consume this click. A preview appears at the next valid surface and the next placement click places the first copy. A scene selection alone never supplies a copy source. |
| Select, with no eligible browser object | Click empty space | Clear the scene selection and stay in Select. An empty-space drag still draws a selection box. Decide click versus drag on release. Shift/Ctrl selection, gizmo hits, and Alt camera keep their gestures. |
| Place | Press Esc | Discard the uncommitted preview or adjustment and return to **Select** with the source remembered. Line and Brush remain explicit tool choices. |
| Line, drawing an unfinished line or Continuous chain | Press Esc | Discard unfinished points and stay in **Line**, ready to draw again. Keep any completed Continuous spans together as a local row. Esc never submits the chain, even with **Finalize after edits** on. |
| Line, editing a saved line | Press Esc | Discard any uncommitted handle drag, deselect the row, and stay in **Line**. Previously accepted local edits remain available. **Finish edit** is the action that can publish them. |
| Line, ready for a new start with no edit active | Press Esc | Return to **Select**. Thus one Esc exits an idle Line tool, and two exit a line in progress. A popup or armed eyedropper consumes its own Esc first. |

### Viewport Delete and scale

| When I… | Proposed response |
| --- | --- |
| Right-click a selected object in Select and choose **Delete selection** | Preserve the selection as the menu opens. Show its scope, e.g. **1 bench + 1 line (6 hedges)**. Remove the captured local selection together. A selected line contributes its guide and each member once. One Undo restores the entire local operation. |
| Right-click outside the selection | Show the new target as selected before offering Delete. An independent object targets just itself. A member of an editable local line targets that whole line. Empty space offers no object Delete. Browser **Hide from Arrange** and **Remove link from pack** still apply only inside the browser. |
| Select live objects, or combine live objects and local drafts | Live-only Delete uses the viewer’s permissions and confirmation. **Recommended:** disable combined Delete for mixed local/live selections until each scope has an explicit action. Queued or unconfirmed entries cannot be silently skipped or removed as local drafts. |
| Hold **Ctrl+Shift** | In Place or during an active selection move, vertical mouse movement adjusts eligible uniform scale. In idle Select, the chord shows the native **Stretch** gizmo for an eligible selection. Drag its handle to scale, or use the explicit Stretch control. List the chord in Arrange shortcuts and in the control’s tooltip. |
| Scale a group or combine modifiers | Require every member to be eligible. Uniform scale changes sizes and spacing about the same visible pivot, including selected line guides. Shift alone adds to selection, Ctrl alone removes, and a box drag keeps the operation it started with. Ctrl+Shift+Alt retains native camera pan. |

**Build 22 evidence.** Ordinary Arrange Esc routes to Select. New guides fall back to Straight when the previous guide is gone. Place already recognizes Ctrl+Shift, while neutral Select uses a separate Stretch gizmo. The live-world context menu’s Delete path takes the clicked root ID. Single-target deletion of a multi-selection is user-reported in Arrange, with that live path confirmed in source. [Line interaction](../crates/aurora-viewer/src/build/arrange_line/interaction.rs) · [New line defaults](../crates/aurora-viewer/src/build/arrange_line.rs) · [Esc routing](../crates/aurora-viewer/src/build/ui/keyboard.rs) · [Modifier routing](../crates/aurora-viewer/src/app/placement_input.rs) · [Local Stretch](../crates/aurora-viewer/src/build/draft_gizmo.rs) · [World context menu](../crates/aurora-viewer/src/app/context_menu.rs)

### Object browser and panel

| When I… | Proposed response |
| --- | --- |
| Open Arrange with an object remembered | The **Inventory** branch starts collapsed. The active object is still visible in the cycling row. Opening the branch, expanding a folder, or right-clicking a row leaves the active source, tool, and scene selection alone. |
| Type in the browser header | The inline search field fills the left side. **Folder+**, **Delete**, and **Add from Inventory** stay right-aligned on that row. Search shows matching rows with enough path to distinguish identical names, including in collapsed folders. Choosing a result applies it. Clearing the search restores my previous expansion state. |
| Cycle objects | A large left arrow and right arrow sit at the opposite edges of a full-width row, with the active object's name centered between them. A long name truncates on one line and has a full-name tooltip. The arrows keep their positions across changes of name, eligibility, or appearance. |
| Collapse the browser or scroll the options | The collapsed tree becomes one non-scrolling active-object row directly above the arrows. Both arrows remain usable. Expanding restores the previous tree height and position. The browser and tool strip stay pinned while the options below scroll. See the scrolling decision below for long trees. |
| Choose a tool or cancel | **Select**, **Place**, **Line**, and **Brush** share a row with a separate **Cancel** at the far right. These positions stay fixed as values and selection change. |
| Right-click a row and choose **Find original** | Opens the main Inventory, expands the enclosing folders, scrolls to the exact object or folder, and selects it. A pack link resolves to its original. An unavailable or broken target gives a row-level explanation. The operation leaves the current Arrange edit intact. |
| Drag an object within the browser | **Recommended:** Inventory → pack creates a link. Pack link → another pack moves that link. Highlight valid destinations during the drag. An invalid target or a drop back on the same folder leaves both folders intact. Real Inventory folders are browse-only destinations. |
| Click **Delete** on an Inventory row | The prompt reads **Hide “Hedge” from Arrange?** This hides that occurrence, or the subtree for a folder, from Arrange browsing, search, and cycling. A separately curated pack link can still be used. Provide **Show hidden** and **Restore**. Remember exclusions per account and grid. |
| Click **Delete** on a pack link | The prompt reads **Remove “Hedge” link from “Garden”?** It removes that inventory link only. Right-click menus use the same action names and consequences. **Don’t ask again in Arrange** applies only to this browser’s confirmations. Native Inventory keeps its own preference. |
| Hide or remove the currently active row | Existing placements and a selected line retain their saved objects. If eligible objects remain in the chosen set, the arrows offer the next one for future placement. Organizing the browser is a separate action from explicitly choosing a replacement for a line. |

### Feedback and eyedropper

| When I… | Proposed response |
| --- | --- |
| Rapidly change objects while previews load, succeed, or fail | The controls stay in place. With development diagnostics enabled, a **Debug history** button opens a separate window with timestamped preparation and appearance events. A failure needing a decision, such as a draft that failed to save, offers a fixed-position action with details on demand. |
| Arm the eyedropper and hover over a local preview or its placeholder | Outline the visible target that a click would sample. Clicking uses that member’s recorded eligible inventory original. Sampling one hedge on a randomized line picks that hedge's object. Respect occlusion so a foreground preview intercepts a pick aimed through it. |
| Sample a live object, miss, or press Esc | For a live object, use a verified original or let me choose among inventory matches with their paths. A miss, unavailable original, or cancelled match leaves the source and edit intact. Esc exits sampling first. Keep the tool, selected line or group, and browser visible throughout. |
| Shift-drag or Ctrl-drag a selection box | While dragging, outline what would actually be **added** or **removed**, with a visible + or − cue in addition to color. Update as objects enter or leave the box. A hit on one eligible line member previews its whole line and guide once. Release applies exactly that preview. Esc keeps the original selection. |

Build 22’s eyedropper click uses a world-object hit. Select also tests local geometry and markers, and local entries store their inventory item. This explains a missed local target. The precise cause of any particular live-world miss remains unverified. The marquee currently clears hover during the drag and computes selection on release. Preparation and notice rows are inserted above other controls. [Eyedropper input](../crates/aurora-viewer/src/build/object_placer/direct.rs) · [Local picks and marquee](../crates/aurora-viewer/src/build/object_placer/selection.rs) · [Draft entries](../crates/aurora-viewer/src/build/local_draft.rs) · [Appearance rows](../crates/aurora-viewer/src/build/ui/placer.rs) · [Notice row](../crates/aurora-viewer/src/build/ui/make_live.rs)

### Selection controls and movement

| My scene selection | Controls and effects proposed for Select |
| --- | --- |
| One independent local object | Show the relevant Place controls immediately, including height, rotation, and eligible scale with precise input. Edits apply to that placement. Preserve the defaults for future copies. |
| One editable local line | Show its source and line rules, including spacing, object rotation along the path, and side/height offsets. Those values affect copies relative to the guide. Moving or rotating the entire line carries the guide and copies together. **Finish edit** retains its existing publication boundary. |
| Multiple local objects or lines | Show common Place-style transforms. Height raises or lowers the whole group equally. Rotation turns the group about one pivot. Fields with different starting values show **Mixed**. Line handles, spacing, and per-line source replacement are available only with one line selected. Choosing an object in the browser sets the future placement source. |

**Recommended move gesture.** A plain click on an object selects it and leaves it in place. Dragging an already-selected body past the normal drag threshold picks up the existing selection at the point grabbed. The preview follows the cursor as in Place. Release over a valid target commits one move and keeps the selection. An explicit **Move selection** action offers the hands-free Place gesture of aiming and then clicking to drop. Esc restores the starting poses and selection. While Select is idle, Shift alone adds and Ctrl alone removes. Once a move is active, Shift or V adjusts height, Ctrl rotates, and Ctrl+Shift adjusts eligible uniform scale. Native Alt camera suspends the preview without dropping it.

**Group geometry.** Preserve spacing and relative heights during translation, including over uneven ground. Rotate the entire formation about one visible pivot. Move each independent object and each line with its guide exactly once. A deliberate uniform scale changes the formation's spacing and object sizes together and requires every member to support it. One accepted gesture creates one undo step. An invalid destination leaves the original group intact. Movement never creates additional copies. Publication follows the existing completion rules.

### Decisions to settle before building

| Question | Recommendation |
| --- | --- |
| How should an expanded tree expose folders that extend beyond its height? | Let the **expanded tree** scroll inside its own bounds when the pointer is over the rows. The header and arrows stay pinned. With the browser collapsed, only the lower options scroll. |
| Can dragging reorder the objects inside one pack? | Support moving links **between** packs first. If manual ordering is wanted within a pack, arrows and sequential placement should follow that same saved order. |
| What should Delete do to a pack folder or a real object someone stored directly inside one? | Offer **Hide from Arrange**. Reserve inventory removal for an individually identified pack link. This keeps originals safe even in a folder containing both links and real objects. |
| What does height mean for an older placement with no saved surface contact? | Show a signed **Height adjustment** from its current position. Use a surface-relative offset only when the contact is known. A group height adjustment translates everyone equally. |
| Which selections get the new move behavior first? | Start with editable local drafts, including local lines plus independent local objects. Keep live-only selection on its existing permission-aware transforms. A combined local/live selection can be inspected without offering a common move until partial live failures have a defined recovery behavior. |

**Acceptance examples.** Rapidly cycle a measured object, an unloaded object, and one with a long name while clicking the same arrow. Sample a local randomized hedge in front of a live object. Preview adding and removing a bench and one hedge line with a box. Move that selection over a slope, cancel once, then commit and undo once. Hide an Inventory original and remove its separate pack link, then confirm the original is still present and the main Inventory retains its delete prompt setting.

## Keeping this map current

For a new design conversation, start with the shipped build table and the next design review. Record a requested change as **current gesture → observed result → requested result**. Mark unresolved alternatives **Open**. Mark a rule implemented only when the implementation is identifiable. Cite the build and source, test or viewer observation. Record reports that disagree with the map alongside the relevant rule until reproduced. The [client walkthrough](OBJECT_PLACER_CLIENT.md) and [original prototype study](OBJECT_PLACER_DESIGN.md) provide historical detail.
