# Aurora Arrange 26 for Windows x64

Arrange 26 continues Arrange 25 at commit `27d0a4b`. It adds shared transform controls, per-axis scale locks, viewport selection of saved lines, and context-sensitive Escape and Delete. It uses Aurora commit `455492caf859e9e766378bce4107e120b7d11fd5` and Rust 1.100.0.

## Build and launch

Extract the complete ZIP into its own folder, for example `C:\Aurora\Arrange26`. Leave `Aurora-Arrange-26-Source.zip` and its SHA-256 file beside `Build.cmd`. In a checkout or GitHub source download, use the launchers in `tools\arrange-windows`.

| Build | Launch when the build reports **Ready** |
| --- | --- |
| **Build Release.cmd** for regular use and frame-rate comparisons | `Viewer-26-Release\aurora-viewer.exe` |
| **Build.cmd** for development and the offline workshops | **Run.cmd** or `Viewer-26\aurora-viewer.exe` |

Install Visual Studio's x64 C++ tools, a Windows SDK, Git and Rust. The builder locates the x64 Visual Studio environment and can install the pinned Rust toolchain through rustup. The first build downloads dependencies. CMake is required for the Release build's bundled OpenXR loader.

Both profiles check the packaged viewer's version against `0.9.14-beta.20261128.2+10.g455492caf.arrange.26`. The same version appears in **About**. The builder also checks the Windows executable's fixed file and product versions, both `0.9.14.26`. Each profile has its own output folder. Build 26 has its own extracted source and Cargo output paths. Existing Aurora preferences and saved local drafts continue to use the same locations. Build 26 opens regional journals from Builds 24 and 25. A saved line remembers its variation settings and axis locks after you close the viewer. After Build 25 journals a Make Live request with a separate initial rez position or a vertical search range, use Build 25 or later for that region. Build 24 cannot read that new record. To keep a rollback copy, close the viewer and back up the `arrange-drafts` folder under `%APPDATA%\Aurora\AuroraViewer\config\accounts\<account UUID>` before the first Make Live in Build 25.

**Build.cmd -Test** runs the Arrange, preview, local draft and painter tests. **Offline Demo.cmd** launches the development build's synthetic workshop. Build logs are under `build-logs`. For a long Windows user profile path, use a shorter writable intermediate directory, for example `Build.cmd -Release -WorkRoot D:\A26`.

## Local editing

Open **Build → Arrange**. If the region reports that it cannot calculate the overhead rez position, enable **Prepare previews on terrain** while standing near buildable ground. A temporary copy can appear beneath your avatar while its appearance loads. Choose an inventory object or pack in the browser. Its arrows cycle eligible objects. Right-click an item and choose **Find original** to open its Inventory location. Hiding an ordinary inventory row affects the Arrange view. Removing a pack link keeps the original in Inventory.

| Tool | How to use it |
| --- | --- |
| **Select** | Click an object or local line member to select it. Shift adds and Ctrl removes with a click or a box. Right-click a selected local object to act on the selection. Esc from idle Select returns the camera to your avatar. Delete removes the explicit local selection as one undoable edit. A bench and an entire line move together. Hold Ctrl+Shift to show the Stretch gizmo on an eligible local selection. |
| **Place** | With an active object, a short click on empty space in Select arms Place. The next click on valid support places one object. Shift adjusts height, Ctrl rotates, and Ctrl+Shift scales eligible objects. Lock X, Y or Z to hold that dimension steady while scaling. Alt uses the native camera. Esc returns to Select. |
| **Line** | Choose Straight, Curve, Complex Curve, or Continuous. A quick right-click or Ctrl+left-click removes the last unfinished point. In Continuous it stops drawing and retains completed spans locally. A repeat left-click on the last handle can finish a simpler shape. Continuous snaps the next handle along the previous span’s tangent. Finish a chain by clicking its last endpoint again or choosing **Finish chain**. Esc abandons unfinished work and leaves Line ready. Esc from an idle Line returns to Select. Click a saved guide or member to reopen it. Click empty buildable space to start another line with your last shape. **Find line…** lists offscreen lines by number. |
| **Brush** | Paint a stroke by pressing and dragging. Right-click erases one dab and right-drag erases a stroke. Shift adjusts height, Ctrl spacing, and Ctrl+Shift radius. Avoid crowding checks earlier brush strokes. |

**Finalize after edits** starts off. Turn it on to publish a completed Place click, new line, finished chain, brush stroke or saved-line edit. For a saved line, trying several source objects or adjusting its handles leaves it editable until **Finish edit**. **Make Live** offers selected or all local objects when a subset is selected. **Clear** removes all remaining local placements in the region. Finished live objects use ordinary viewer permissions and transforms.

After a development build, **Offline Demo.cmd** opens a synthetic region in Select with two paving objects and a session-only local draft. See **TRY.md** for the Windows walkthrough. The full interaction map is in **docs/ARRANGE_INTERACTIONS.md** inside the source archive.
