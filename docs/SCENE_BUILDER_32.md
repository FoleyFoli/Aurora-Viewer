# Scene Builder 32 — recovered release notes

**Source recovered and reconciled on December 2, 2026.** This is the existing Build 32, not a new executable build or a new feature revision. Aurora base identifier: `455492caf`. The Windows kit reports `v0.9.14-beta.20261128.2+10.g455492caf.scene-builder.32`.

## Changes since the last published fork (Build 29)

- [Build 30](SCENE_BUILDER_30.md): shared tool/draft history, editable line point undo, terrain-following guides, group surface placement, safe local brush erasing and draft clearing, concurrent publication and delayed cache handling.
- [Build 31](SCENE_BUILDER_31.md): parcel-aware preview preparation (up to eight outstanding samples, reserving known LI or 64 LI for unknown originals), independent Make Live receipts, late-reply recovery, shared property requests and publication progress. Six eligible publication submissions can be outstanding; parcel, identity and permissions still constrain throughput.
- Build 32: the features below, plus the earlier builds' changes. This release retains the existing draft and asset-pack locations; back up existing draft data before testing a recovered build. Do not open newer journal data in an older build just to compare performance.

## Build 32 controls and behavior

| Area | Behavior |
| --- | --- |
| Asset browser | Ctrl-click adds/removes rows across packs; Shift-click selects a range in the visible tree; Ctrl+Shift-click extends it. Objects and folders form a shared pool, deduplicated by eligible original. The existing include-subfolders setting governs eligible descendants. Cycling, random Place/Line/Brush and warming use the pool. Saved lines retain their selected sources. |
| Land impact | The browser shows the pool's distinct eligible count, known LI and unknown count. Selection LI is separate: live roots and individual local placements are counted, including repeated instances of the same source. Local measurements are estimates, not authoritative simulator LI. Unknown values are not treated as zero. |
| Layout | Object options, Placement and Transform use an indented section body (28 egui points). Selection information is placed above the scrolling settings. |
| Line | Shift + mouse motion adjusts height, Ctrl adjusts member rotation, Ctrl+Shift adjusts eligible scale. Modifier gestures leave the guide/spacing fixed and coalesce into an undoable edit. Stationary Ctrl-click retains its unfinished-line point action. |
| Cache | The current pack/pool is remembered even during Make Live. Once publication and actual active placement/carry input clear, eligible work can resume without repeatedly switching tools or pressing Esc. A temporarily unavailable candidate stays queued unless already prepared, failed or no longer in the pool. Amber stage/retry hover includes elapsed time. |
| Make Live | The initial ready placement retains priority in normal scheduling. Eligible later choices can seed an original required repeatedly, or promote a verified duplicate with an independent destination. Normal lookahead is bounded at 16; after four normal bypasses of a head entry it is given priority. Cache-compatible admission has a separate selection path. Actual dispatch still checks donor identity, parcel capacity, permission, scale, surface and unambiguous receipts. A missing acknowledgement is not permission to automatically rez another copy. |

Source anchors: [preview preparation](../crates/aurora-viewer/src/build/object_placer/prepare.rs), [publication](../crates/aurora-viewer/src/build/object_placer/publish.rs), [source pool](../crates/aurora-viewer/src/build/object_placer_source.rs), [browser](../crates/aurora-viewer/src/build/ui/placer_tree.rs), [selection LI](../crates/aurora-viewer/src/build/ui/arrange_source.rs), [Line adjustments](../crates/aurora-viewer/src/build/arrange_line/adjust.rs), [controls](ARRANGE_INTERACTIONS.md).

## Source provenance

The [last published Build 29 commit](https://github.com/FoleyFoli/Aurora-Viewer/commit/0dc621056eacaffe467cbd93c42910bad430583b) was the confirmed `feature/arrange` HEAD during reconciliation. Its official Git tree exactly matched the recovered Build 29 archive after applying the repository's line-ending rules. All four kits' source ZIP SHA-256 values and recorded Git trees matched. Original Git-format patches applied in sequence and reproduced all three later trees. The original local commit object hashes were also reconstructed and matched the recorded IDs.

| Build | Original commit | Original tree |
| --- | --- | --- |
| 29 | `0dc621056eacaffe467cbd93c42910bad430583b` | `8d44b47d218ff1e880a278905be90efcef98e709` |
| 30 | `50792682d7990333452b2397878963af844bb141` | `c6454e6fd22aba6e9402617197ca6ace7ad12444` |
| 31 | `7d64edb2e658a102ba24d1d2d7bd3c8e56bd8260` | `fd239c29cdd350621fda047d3b5cf24337b8f892` |
| 32 | `e5d7c11eeae99592af445520c6e914698faa7ee8` | `46119f299e64c50b7bc3cdd61d87a0517297e4ad` |

The exact recovery patch reproduces the original Build 32 tree. This documentation-only follow-up intentionally changes that tree without incrementing `ARRANGE_VERSION`. No remote branches were changed during recovery. A Git tree and commit hash confirm source identity, not runtime correctness or a signed release.

## Build and verification

Extract the original Build 32 Windows kit or use `tools\arrange-windows\Build Release.cmd` inside the recovered checkout. Launch `Viewer-32-Release\aurora-viewer.exe` from the build-kit directory (or its output directory in the source checkout). Confirm About reports `scene-builder.32`; the build script checks Windows file/product version `0.9.14.32`. Use **Trace Scene Builder.cmd** for cache/publication timings. See the [Windows build guide](../tools/arrange-windows/README.md) and [regression walkthrough](../tools/arrange-windows/TRY.md).

The December 1 delivery reported 327 focused Linux tests and PowerShell/package checks for Build 32. Those are historical reports, not newly executed tests. On December 2, archive checks, Git tree checks, original commit reconstruction, clean patch application and reverse applicability passed. The recovery environment lacked Rust/Cargo and a Windows simulator session; compilation, native Windows execution and live-grid timing were not rerun. Build 32 was delivered, but a successful user-run Build 32 session has not been established.

### Regression priorities

1. Open a cold multi-pack selection with several different originals. During caching, select idle world objects, switch tools, publish a small draft, then choose another uncached pool. Confirm that it starts after eligible publication/carry input clears and capacity permits. Inspect the amber stage tooltip. Verify temporary samples are cleaned up exactly once.
2. Compare repeated-source, mixed-source and tightly spaced Make Live batches on the same parcel, measuring first visible object, last visible object, and final acknowledgement separately. Test ample and constrained capacity, scaled and unscaled entries, late replies, no-copy restrictions, and ambiguous destinations. Confirm exact world count, transforms and outstanding markers.
3. Ctrl/Shift/Ctrl+Shift-select objects and folders across packs; include a duplicate link and nested folder. Compare the browser's deduplicated pool with Place, Line, Brush, cycling and cache preparation. Verify the saved line reopens with the same source choices.
4. Select multiple live roots, several repeated local assets, and a saved line. Compare known and unknown selection LI with actual per-object results. Expand each collapsible section in a narrow floater; confirm controls fit and selection LI stays visible.
5. Exercise Line Shift/Ctrl/Ctrl+Shift gestures, release, undo and redo; verify guide and spacing remain fixed. Recheck ordinary snapping, Alt-camera behavior, Place rotation retention, selection-drag release, brush erasing, clear-draft recovery and draft persistence.

Do not interpret the historical simulated timing comparisons in the earlier release notes as live-grid benchmarks.
