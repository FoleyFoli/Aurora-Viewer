# Aurora Arrange 23 for Windows x64

Arrange 23 adds a context menu for local objects, direct movement of selections, and smooth joins for Continuous lines. It uses Aurora commit `455492caf859e9e766378bce4107e120b7d11fd5` and Rust 1.100.0.

## Build and launch

Extract the complete ZIP into its own folder, for example `C:\Aurora\Arrange23`. Leave `Aurora-Arrange-23-Source.zip` and its SHA-256 file beside `Build.cmd`. In a checkout or GitHub source download, use the launchers in `tools\arrange-windows`.

| Build | Launch when the build reports **Ready** |
| --- | --- |
| **Build Release.cmd** for regular use and frame-rate comparisons | `Viewer-23-Release\aurora-viewer.exe` |
| **Build.cmd** for development and the offline workshops | **Run.cmd** or `Viewer-23\aurora-viewer.exe` |

Install Visual Studio's x64 C++ tools, a Windows SDK, Git and Rust. The builder locates the x64 Visual Studio environment and can install the pinned Rust toolchain through rustup. The first build downloads dependencies. CMake is required for the Release build's bundled OpenXR loader.

Both profiles check the packaged viewer's version against `0.9.14-beta.20261128.2+10.g455492caf.arrange.23`. The same version appears in **About**. The builder also checks the Windows executable's fixed file and product versions, both `0.9.14.23`. Each profile has its own output folder. Build 23 also has its own extracted source and Cargo output paths. Existing Aurora preferences and saved local drafts continue to use the same locations.

**Build.cmd -Test** runs the Arrange, preview, local draft and painter tests. **Offline Demo.cmd** launches the development build's synthetic workshop. Build logs are under `build-logs`. For a long Windows user profile path, use a shorter writable intermediate directory, for example `Build.cmd -Release -WorkRoot D:\A23`.

## Local editing

Open **Build → Arrange**. Choose an inventory object or pack in the browser. Its arrows cycle eligible objects. Right-click an item and choose **Find original** to open its Inventory location. Hiding an ordinary inventory row affects the Arrange view. Removing a pack link keeps the original in Inventory.

| Tool | How to use it |
| --- | --- |
| **Select** | Click an object or local line member to select it. Shift adds and Ctrl removes with a click or a box. Right-click a selected local object to act on the selection. A bench and an entire line move together. Hold Ctrl+Shift to show the Stretch gizmo on an eligible local selection. |
| **Place** | With an active object, a short click on empty space in Select arms Place. The next click on valid support places one object. Shift adjusts height, Ctrl rotates, and Ctrl+Shift scales eligible objects. Alt uses the native camera. Esc returns to Select. |
| **Line** | Choose Straight, Curve, Complex Curve, or Continuous. A repeat click on the last handle can finish a simpler shape. Continuous snaps the next handle along the previous span’s tangent. Finish a chain by clicking its last endpoint again or choosing **Finish chain**. Esc abandons unfinished work and leaves Line ready. Esc from an idle Line returns to Select. The next new line uses your last chosen shape. |
| **Brush** | Paint a stroke by pressing and dragging. Right-click switches between Paint and Erase. Choosing another source preserves the brush action. |

**Finalize after edits** starts off. Turn it on to publish a completed Place click, new line, finished chain, brush stroke or saved-line edit. For a saved line, trying several source objects or adjusting its handles leaves it editable until **Finish edit**. **Make Live** offers selected or all local objects when a subset is selected. **Clear** removes all remaining local placements in the region. Finished live objects use ordinary viewer permissions and transforms.

After a development build, **Offline Demo.cmd** opens a synthetic region in Select with two paving objects and a session-only local draft. See **TRY.md** for the Windows walkthrough. The full interaction map is in **docs/ARRANGE_INTERACTIONS.md** inside the source archive.
