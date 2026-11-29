# Aurora Arrange 21 for Windows x64

Arrange 21 builds on the four line shapes and snapping controls in Arrange 20. It uses Aurora commit `455492caf859e9e766378bce4107e120b7d11fd5` and Rust 1.100.0.

## Build and launch

Extract the complete ZIP into its own folder, for example `C:\Aurora\Arrange21`. Leave `Aurora-Arrange-21-Source.zip` and its SHA-256 file beside `Build.cmd`. In a checkout or GitHub source download, use the launchers in `tools\arrange-windows`.

| Build | Launch when the build reports **Ready** |
| --- | --- |
| **Build Release.cmd** for regular use and frame-rate comparisons | `Viewer-21-Release\aurora-viewer.exe` |
| **Build.cmd** for development and the offline workshops | **Run.cmd** or `Viewer-21\aurora-viewer.exe` |

Install Visual Studio's x64 C++ tools, a Windows SDK, Git and Rust. The builder locates the x64 Visual Studio environment and can install the pinned Rust toolchain through rustup. The first build downloads dependencies. CMake is required for the Release build's bundled OpenXR loader.

Both profiles check the packaged viewer's version against `0.9.14-beta.20261128.2+10.g455492caf.arrange.21`. The same version appears in **About**. The builder also checks the Windows executable's fixed file and product versions, both `0.9.14.21`. Each profile has its own output folder. Build 21 also has its own extracted source and Cargo output paths. Existing Aurora preferences and saved local drafts continue to use the same locations.

**Build.cmd -Test** runs the Arrange, preview, local draft and painter tests. **Offline Demo.cmd** launches the development build's synthetic workshop. Build logs are under `build-logs`. For a long Windows user profile path, use a shorter writable intermediate directory, for example `Build.cmd -Release -WorkRoot D:\A21`.

## Use a local draft

Open **Build → Arrange**. Leave **Finalize after edits** off while editing locally. Use **Search my inventory** to select an eligible copyable object, or **Packs** to select an asset pack. Check the **Active asset** name before placing.

- **Direct** adds an instance to the draft on a placement click. Hold Shift and move vertically to change height, Ctrl for rotation, or Ctrl+Shift for scale on eligible assets. Alt+left-drag uses the native camera. The default position lock key is L.
- **Line** saves the completed path and immediately previews the first point of a new line with the same settings. With **Continuous**, choose **Finish chain** after the last completed section to start an independent chain.
- **Brush** paints a stamp on click and spaces additional stamps along a drag. Right-click switches between Paint and Erase. In Erase, click or drag across brush placements.
- **Cancel** or **Esc** returns Direct, Line or Brush to viewport selection. Click a local object to select it. Shift-click or Shift-drag adds to the selection. Ctrl-click or Ctrl-drag removes. Shift-clicking a local line member also opens its line editor.
- Local objects draw from sampled appearances. An uncached asset can require one temporary simulator object, visible in the region until Arrange captures the appearance and sends the sample to Trash. A disconnect can leave this sample on the parcel. Local placements themselves use no parcel capacity.

Returning to the same region with the same grid, account and computer restores saved paths, local objects and source settings. Appearance templates live in viewer memory. After a restart, an object can display a marker while its appearance is acquired again.

## Draw a local line

| Shape | Click sequence |
| --- | --- |
| **Straight** | Click the start, move to preview, then click the endpoint. |
| **Curve** | Click the start and the bend handle. Move away from the handle to preview the curve, then click the endpoint. For a straight section, click again within the handle’s small on-screen dead zone. |
| **Complex curve** | Click the start, two bend handles in order, then the endpoint. The first handle sets the departure direction and the second sets the approach. |
| **Continuous** | Start a Curve and confirm its endpoint. This becomes the next section’s start. Set the next bend handle and endpoint. **Finish chain** saves the completed sections and starts a fresh chain. |

Bend handles control the curve from outside it. When **Snap to lines** is on, a nearby saved endpoint takes priority. A saved junction in a chain is also a snap target. Between these points, the cursor can snap anywhere along the saved path. **Snap 90°** pulls a bend close to perpendicular against its incoming guide. Both toggles work independently. Normal left clicks place or select line controls. Hold Alt to use the native camera, then release it to resume at the same drawing stage.

**Asset spacing** measures metres along the guide between successive placement positions. Use the slider for broad changes or enter 0.25–256.00 m in 0.01 m increments. A 10 m straight guide at 3 m spacing produces positions at 0, 3, 6 and 9 m. Continuous carries spacing across each join. **Face along line (local +X)** turns the asset with the path. **Rotation offset** adds a fixed yaw from −180° to +180°, which lets you rotate a sideways-authored fence or hedge by 90°. **Side offset** moves the placements left (positive) or right (negative) relative to the drawing direction. The editor samples the support under the offset row. **Height offset** then raises or lowers it along world Z. Moving the row sideways keeps the guide available for snapping along its original path.

## Edit a saved line

Shift-click one of its local objects or choose its row under **Saved lines**. The panel restores the line's source, displayed asset, spacing, rotation, offsets and eligibility settings. A saved pack also restores **Random Asset** and its nested-folder option. Drag a handle to reshape the guide, choose another inventory asset or pack to replace the row, or edit **Max object LI** and **Allow unmeasured objects** to change which items qualify. A personal LI cap requires a measured item within the cap. If the source has no eligible items, the previous saved row stays available while you adjust the settings. Older saved lines retain their geometry and individual assets. A Build 19 or 20 line predates saved source rules, so editing an old line starts from the chosen member's inventory item.

A selected local line stays editable while all of its members are local. After publishing part of a row, you can select the remaining individual draft objects for Make Live or Clear. Published objects can be selected and transformed in the world with the usual permissions. To keep re-spacing or changing an entire row as a path, finish those edits before publishing its first member.

## Make placements live

Leave **Finalize after edits** off to keep working locally. **Make Live** asks for confirmation. If you have selected some of the local objects, choose the selection or the entire region draft. **Clear** removes the current region's local placements. Objects already placed in the simulator stay in the region.

With **Finalize after edits** enabled, completing a line or choosing **Finish chain** submits the completed row. Direct placements and completed brush strokes can also be finalized automatically. The viewer checks each destination, places the first copy and uses a verified placed object as a duplicate source when eligible. If the source cannot be reused safely, the viewer requests a fresh inventory copy. It reconciles each simulator result with the corresponding local placement. A paused queue leaves unsubmitted objects available to place later. If the simulator's reply is inconclusive, inspect the prompted location before retrying it.

For disconnected testing, **Offline Demo.cmd** opens the built-in synthetic workshop.
