# Arrange interactions

**Place** means placing a single asset. Build 21 calls this tool **Direct**.

## Planned changes

Build 21 opens in Direct/Ready. Confirming an asset from Select currently leaves Select active.

| When I… | Arrange should… |
| --- | --- |
| Open Arrange, even with an asset remembered | Enter **Select**. I can immediately click or box-select objects. |
| Open the asset picker from Select | Show inventory and packs. Browsing keeps the current selection. Cancel returns to Select. |
| Confirm an eligible asset from Select | Enter **Place** with a preview at the cursor. My next valid left-click places the first copy. |

The picker follows the active tool. **While editing a saved line**, choosing a replacement keeps me in Line and changes that row. Preserve this Build 21 behavior.

## Current behavior · Build 21

| When I… | What happens |
| --- | --- |
| Press **Cancel** or **Esc** in Direct, Line or Brush | The unfinished gesture and selection clear. I return to **Select**. |
| Hover in Select | The object’s visible silhouette highlights. |
| Click or box-select | The result replaces my selection. An empty click clears it. **Shift** adds and **Ctrl** removes, with either a click or a box. |
| Drag a Move, Rotate or Stretch handle | The native gizmo transforms the eligible selection. |
| Shift-click a local line member | Its line opens with its asset or pack and rules restored. Changing the asset, randomization, land-impact rules or spacing updates that row. |
| Alt-drag while drawing | The camera moves. Releasing resumes the line with its pinned points intact. |
| Click or drag with Brush | A click stamps once. A drag paints a stroke. Right-click switches between Paint and Erase. |

### Drawing a line

| Mode | What my clicks do |
| --- | --- |
| **Straight** | Set the start, then the end. |
| **Curve** | Set the start, then the bend handle. Click again inside the handle’s dead zone to finish straight, or move away and click the curved endpoint. |
| **Complex Curve** | Set the start, two bend handles, then the end. |
| **Continuous** | Each endpoint starts the next curve. **Finish chain** ends the row. |

Finishing a line readies the first point of a new one. **Snap to lines** targets endpoints, junctions and points along a saved path. **Snap 90°** applies independently to the bend’s incoming direction.

### Local and live objects

| When I… | What happens |
| --- | --- |
| Finish a placement, line or brush stroke | It stays local by default. With **Finalize after edits** on, that edit goes live. Repeated assets use a confirmed world copy when eligible. |
| Click **Make Live** with 20 of 50 local objects selected | I can publish the selected 20 or all 50. With automatic finalization off, publishing always asks for confirmation. |
| Click **Clear**, even with only some objects selected | All local placements in this region clear. Published objects stay in the world. |

A line can be edited as a row while every member is local and unqueued. Published members use ordinary world-object editing.

**Updating this document** — Record new decisions under *Planned changes*. When a build implements one, move the rule into *Current behavior* and update the build number.
