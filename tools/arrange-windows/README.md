# Aurora Scene Builder 35 for Windows x64

Scene Builder 35 continues Build 34 on the Aurora **v0.9.14** base. Extract the complete Windows kit to a short path such as `C:\Aurora\SceneBuilder35`. Keep the nested source ZIP and its adjacent SHA-256 file together. From a Git checkout, run these same launchers in `tools\arrange-windows`.

| Task | Run | Output |
| --- | --- | --- |
| Build for normal use or performance comparisons | **Build Release.cmd** | `Viewer-35-Release\aurora-viewer.exe` |
| Enable cache and Make Live timing logs | **Trace Scene Builder.cmd** after a Release build | The Release viewer with detailed Scene Builder logging |
| Build for development | **Build.cmd** | **Run.cmd** opens `Viewer-35\aurora-viewer.exe` |
| Try the synthetic workshop | **Offline Demo.cmd** after a development build | Two paving objects and a session-only draft |
| Include regression tests | **Build.cmd -Test** | The test results in `build-logs` |

Install Visual Studio C++ x64 Build Tools, a Windows SDK, Git and Rust with rustup. The launcher selects the repository’s pinned Rust 1.100.0. A Release build also needs CMake for the bundled OpenXR loader. The first build downloads dependencies. If the Windows profile path is long, choose a short writable directory for intermediates, for example `Build.cmd -Release -WorkRoot D:\A35`.

The launcher verifies the source ZIP’s SHA-256, builds the viewer, and checks the x64 stack reserve and version of the packaged executable. **About** should show `0.9.14+geed10a210.scene-builder.35`. The Windows file and product versions should both read `0.9.14.35`. The source commit and tree are listed in the kit’s **SOURCE-COMMIT.txt**. The included patch is the complete difference from Build 34.

## Using Scene Builder

Open **Build → Scene Builder**. Choose an object or asset pack, or combine browser rows with Ctrl-click and Shift-click. **Place**, **Line**, and **Brush** each create local draft placements. **Select** edits them. The tool row also contains the highlight toggle and eyedropper. The footer shows parcel impact and the draft count, with equal **Clear draft** and **Make Live** buttons. The **Placement** heading holds the Advanced gear. Choose **Make Live** when the draft is ready to publish.

The first preparation of an eligible original can require a temporary sample. Geometry and verified face assignments activate the preview while cosmetic textures stream; a later session can restore a verified appearance from Aurora’s cache. The contextual bottom strip shows keycaps for **1–4**, a three-second asset preview and a pin arrow. Brush pools show their eligible thumbnail collection. Run **Trace Scene Builder.cmd** after an optimized build to compare a cold original with a warm restart. The viewer writes its trace to `%LOCALAPPDATA%\Aurora\AuroraViewer\data\logs\aurora-<pid>.log`. Build transcripts are separate.

**TRY.md** contains the build checks and in-world regressions. The source archive includes **docs/SCENE_BUILDER_35.md** and the full control reference in **docs/ARRANGE_INTERACTIONS.md**.
