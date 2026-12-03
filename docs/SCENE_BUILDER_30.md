# Scene Builder 30

Build 30 continues the Windows-tested Build 29 fork at `0dc6210`, on Aurora `455492caf`. Run **Build Release.cmd** and open `Viewer-30-Release\aurora-viewer.exe`. **Trace Scene Builder.cmd** starts that same optimized build with timing logs enabled.

## Editing

- **Undo and redo.** Ctrl+Z, Ctrl+Y and Ctrl+Shift+Z share the edit order of tool controls, regional draft edits and eligible world operations. Undo a line point before finishing the shape, undo a completed line back into editing, or step back through offset, rotation, scale and brush controls. A continuous drag is one edit. Completed regional edits use the existing journal. Unfinished tool settings and points keep session history.
- **Brush.** Right-click and right-drag erase local brush entries during Make Live. A completed local erase withdraws the affected unsent entries, including one still in parcel preflight. A sent request finishes using its original receipt. In local mode, Place entries, Line members and live world objects are outside the brush eraser's scope.
- **Clear draft.** One click removes unsent local entries and dismisses unconfirmed markers. Requests that have already gone out retain their receipts so they can finish. If one subsequently times out, or the viewer closes first, its cleared marker retires automatically. Clear sends no world delete or replacement rez. Undo restores the unsent part of the clear. Existing Build 29 journals open in Build 30. After clearing an unconfirmed marker or making a tool edit that discards a journaled redo, reopen that journal with Build 30 or later.
- **Select.** Local group body drags can fit each object's base to its own support while preserving horizontal spacing. With Free selected the formation moves rigidly. In a live selection, a body drag can start while the Scene Surface panel preview is showing. Native axis handles keep their constrained movement.
- **Guides.** A ground line follows the triangles of the received heightfield across ridges and dips. Drawing and picking use the same subdivided path. Mixed terrain/deck lines drape their ground spans and preserve elevated spans above the land. An unavailable terrain patch leaves a gap. Line strokes, control points, the Place contact and the Brush ring have stronger outlines. The brush shows the Aurora danger colour throughout an erase stroke.

## Caching and publication

An automatic cache request with no candidate after four seconds can yield its foreground slot. The viewer can still recognize its original reply while a distinguishable sibling starts on a parcel with sufficient headroom. A sample with a candidate keeps its normal identity check. The three-sample limit includes late requests and temporary copies awaiting cleanup. Matching names/creators, limited capacity or ambiguous replies can still require waiting. A pack row's warning icon provides its failure reason on hover. The debug history keeps the named event and its timing.

Make Live can keep up to six eligible submissions outstanding on the same parcel. A verified duplicate donor, known peak LI at the necessary dimensions, distinguishable destinations and spare parcel capacity allow multiple copies to wait for the simulator at the same time. The first inventory rez requires its own identity check. Cold or uniquely resized entries, overlapping destinations and explicit per-object LI limits can still advance sequentially. A missing acknowledgement never starts a replacement copy automatically. The completion trace records actual duplicate sends, peak outstanding jobs and peak jobs waiting for identity.

## Testing on a parcel

Use the [Windows walkthrough](../tools/arrange-windows/TRY.md) for a 300-entry timing comparison against Build 29, the Mossy Rock cache case, input during publication and group placement on stepped ground. Measure time to the last visible copy separately from time to the final confirmation. For count comparisons, run the timed batch without edits, then exercise the eraser in a separate batch.

## Controlled comparison

The offline simulator ran 300 placements in the same layout, alternating two measured originals on a parcel with ample capacity. It advanced the viewer clock in 50 ms steps and delayed each duplicate’s first world update by 600 ms. Both versions produced 300 distinct world roots at the saved positions and rotations.

| Measurement | Build 29 | Build 30 |
| --- | ---: | ---: |
| Simulated time to final confirmation | 224.2 s | 38.5 s |
| Peak duplicate requests awaiting their first reply | 1 | 6 |
| Parcel queries | 599 | 129 |

This test exercises the viewer's scheduler and normal build commands with an in-memory draft journal. Windows disk flushes, live simulator throttling, network conditions and cold assets contribute to real parcel timings.
