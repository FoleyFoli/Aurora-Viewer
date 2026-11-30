# Aurora Arrange 22 for Windows x64

Arrange 22 adds a shared object tree, whole-line selection and an explicit finish for saved-line edits. It uses Aurora commit `455492caf859e9e766378bce4107e120b7d11fd5` and Rust 1.100.0.

## Build and launch

Extract the complete ZIP into its own folder, for example `C:\Aurora\Arrange22`. Leave `Aurora-Arrange-22-Source.zip` and its SHA-256 file beside `Build.cmd`. In a checkout or GitHub source download, use the launchers in `tools\arrange-windows`.

| Build | Launch when the build reports **Ready** |
| --- | --- |
| **Build Release.cmd** for regular use and frame-rate comparisons | `Viewer-22-Release\aurora-viewer.exe` |
| **Build.cmd** for development and the offline workshops | **Run.cmd** or `Viewer-22\aurora-viewer.exe` |

Install Visual Studio's x64 C++ tools, a Windows SDK, Git and Rust. The builder locates the x64 Visual Studio environment and can install the pinned Rust toolchain through rustup. The first build downloads dependencies. CMake is required for the Release build's bundled OpenXR loader.

Both profiles check the packaged viewer's version against `0.9.14-beta.20261128.2+10.g455492caf.arrange.22`. The same version appears in **About**. The builder also checks the Windows executable's fixed file and product versions, both `0.9.14.22`. Each profile has its own output folder. Build 22 also has its own extracted source and Cargo output paths. Existing Aurora preferences and saved local drafts continue to use the same locations.

**Build.cmd -Test** runs the Arrange, preview, local draft and painter tests. **Offline Demo.cmd** launches the development build's synthetic workshop. Build logs are under `build-logs`. For a long Windows user profile path, use a shorter writable intermediate directory, for example `Build.cmd -Release -WorkRoot D:\A22`.

## Local editing

Open **Build → Arrange**. The active tool starts at **Select**. Choose **Place**, **Line** or **Brush** to create objects. Choose a folder to use its eligible objects or choose one object to repeat it. The tree and scene eyedropper preserve the active tool.

- **Select** hovers an outline and shows an editable line’s guide. Click a member to select its entire row. Shift adds and Ctrl removes with a click or box. A selection can include independent local objects and multiple lines.
- **Place** adds one local object per valid click. Shift and vertical mouse movement adjust height. Ctrl and horizontal movement rotate. Ctrl+Shift and vertical movement scale eligible objects. Alt uses the native camera.
- **Line** supports Straight, Curve, Complex Curve and Continuous. Click a guide handle to reshape a saved line. Change its object, spacing, rotation, side offset or height while viewing the result. **Finish edit** completes that edit.
- **Brush** paints on click or drag. Right-click switches between Paint and Erase. Switching the source keeps the brush action and settings.

**Finalize after edits** starts off. Turn it on to publish a completed Place click, new line, finished chain, brush stroke or saved-line edit. For a saved line, trying several source objects or adjusting its handles leaves it editable until **Finish edit**. **Make Live** offers selected or all local objects when a subset is selected. **Clear** removes all remaining local placements in the region. Finished live objects use ordinary viewer permissions and transforms.

After a development build, **Offline Demo.cmd** opens a synthetic region in Select with two paving objects and a session-only local draft. See **TRY.md** for the Windows walkthrough. The full interaction map is in **docs/ARRANGE_INTERACTIONS.md** inside the source archive.
