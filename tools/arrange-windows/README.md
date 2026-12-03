# Aurora Scene Builder 33 for Windows x64

Build 33 continues Scene Builder 32 on Aurora `455492caf`. Open **Build → Scene Builder** to use the tool. Regional drafts and asset packs keep their existing locations.

## Build and launch

Extract the full ZIP to a short path such as `C:\Aurora\SceneBuilder33`. Leave `Aurora-Scene-Builder-33-Source.zip` and its adjacent SHA-256 file in place. From a Git checkout, the same launchers are in `tools\arrange-windows`.

| What you want | Run | Then open |
| --- | --- | --- |
| Optimized viewer for normal use and timing comparisons | **Build Release.cmd** | `Viewer-33-Release\aurora-viewer.exe` |
| Cache and Make Live timing logs | **Build Release.cmd** once | **Trace Scene Builder.cmd** |
| Local development or the offline workshop | **Build.cmd** | **Run.cmd** or **Offline Demo.cmd** |
| Focused regression tests during the build | `Build.cmd -Test` | See the transcript under `build-logs` |

Use Windows x64, the Visual Studio C++ x64 build tools, a Windows SDK, Git, and Rust with rustup. Install CMake for the bundled OpenXR loader in Release. The first build downloads dependencies and selects Rust 1.100.0. A long Windows profile path can use a shorter writable intermediate directory, for example `Build.cmd -Release -WorkRoot D:\A33`.

After compilation, the launcher packages the viewer and checks its version and x64 stack reserve. **About** ends in `scene-builder.33`, and the executable’s Windows file and product versions are `0.9.14.33`. The ZIP's source hash is checked with SHA-256. Each profile writes to its own Build 33 output folder.

The included **TRY.md** starts with a cold run, a full viewer restart with a warm cache, and a cache-clear comparison. It also includes checks for cross-pack multi-selection, selected land impact, Line modifiers, switching packs during Make Live, and publication order. Compare optimized builds on the same parcel using the same objects. The viewer writes performance records to `%LOCALAPPDATA%\Aurora\AuroraViewer\data\logs\aurora-<pid>.log`. The build transcript records compilation.

## Placement settings

Below the object browser, expand **Object options** for pack and land-impact filters or **Placement** for surface, slope, and mode-specific rules. **Transform** contains offset, rotation, scale, and axis locks. The viewer remembers which sections you fold across restarts.

## Previewing the same object after a restart

The first time Build 33 verifies its temporary sample of an eligible original it can save the appearance information needed to prepare that preview again. Return to the same account and grid and choose the same original or another pack link to it. If the cached description is usable, Scene Builder can rebuild the local preview without rezzing another sample. Loading its assets and preparing them for rendering can still take time. A cold source uses the usual preparation path. Aurora’s cache size limit and **Clear cache** apply to the saved preview data.

## Object measurements on this computer

Scene Builder records land impact, measured dimensions, aggregate bounds and measurement times for eligible originals you use. Records are local to your account and grid. These measurement records contain only those properties. With the viewer closed you can clear the measurements by deleting the `scene_builder_object_info` folder inside your Aurora account settings folder. Your drafts and packs have separate files.

## Local editing

Open **Build → Scene Builder**. If the region reports that it cannot calculate the overhead rez position, enable **Prepare previews on terrain** while standing near buildable ground. A temporary copy can appear beneath your avatar while its appearance loads. Choose an inventory object or pack in the browser. Ctrl-click toggles individual browser rows across packs. Shift-click selects a visible range, and Ctrl+Shift-click adds a range to the current pool. The asset arrows cycle eligible originals. A selected folder and an explicit link to the same original contribute one candidate. Right-click an item and choose **Find original** to open its Inventory location. Hiding an ordinary inventory row affects the Scene Builder view. Removing a pack link keeps the original in Inventory.

| Tool | How to use it |
| --- | --- |
| **Select** | Click an object or local line member to select it. Drag a selected object and release to finish the move. Shift adds and Ctrl removes with a click or a box. Right-click a selected local object to act on the selection. Esc from idle Select returns the camera to your avatar. Delete removes the explicit local selection as one undoable edit. A bench and an entire line move together. Hold Ctrl+Shift to show the Stretch gizmo on an eligible local selection. |
| **Place** | With an active object, a short click on empty space in Select arms Place. The next click on valid support places one object. Shift adjusts height, Ctrl rotates and retains the manual heading for the next copy, and Ctrl+Shift scales eligible objects. Lock X, Y or Z to hold that dimension steady while scaling. Alt uses the native camera. Esc returns to Select. |
| **Line** | Choose Straight, Curve, Complex Curve, or Continuous. A quick right-click or Ctrl+left-click removes the last unfinished point. In Continuous it stops drawing and retains completed spans locally. A repeat left-click on the last handle can finish a simpler shape. Continuous snaps the next handle along the previous span’s tangent. Finish a chain by clicking its last endpoint again or choosing **Finish chain**. Esc abandons unfinished work and leaves Line ready. Esc from an idle Line returns to Select. With **Snap to lines** on, click a visible marker to pin a new point. Click a member away from a snap marker to reopen its line. Click empty buildable space to start another line with your last shape. **Find line…** lists offscreen lines by number. |
| **Brush** | Paint a stroke by pressing and dragging. Right-click erases one dab and right-drag erases a stroke. Shift adjusts height, Ctrl spacing, and Ctrl+Shift radius. Avoid crowding checks earlier brush strokes. |

**Finalize after edits** starts off. Turn it on to publish a completed Place click, new line, finished chain, brush stroke or saved-line edit. For a saved line, trying several source objects or adjusting its handles leaves it editable until **Finish edit**. **Make Live** offers selected or all local objects when a subset is selected. **Clear draft** removes unsent placements and dismisses unconfirmed draft markers with one click. An already-sent request can finish in the world. Undo restores the unsent local placements. Finished live objects use ordinary viewer permissions and transforms.

After a development build, **Offline Demo.cmd** opens a synthetic region in Select with two paving objects and a session-only local draft. See **TRY.md** for the Windows walkthrough. The full interaction map is in **docs/ARRANGE_INTERACTIONS.md** inside the source archive.
