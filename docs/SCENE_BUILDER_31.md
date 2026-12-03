# Scene Builder 31

Build 31 continues the Build 30 source at `5079268`, on Aurora `455492caf`. Extract the Windows kit and run **Build Release.cmd**. **Trace Scene Builder.cmd** starts the optimized viewer with cache and publication logs enabled.

## Preview caching

Pack preparation admits distinguishable originals as soon as parcel permissions and capacity allow. Up to eight temporary samples can be outstanding, including unresolved requests and samples awaiting removal. Each sample reserves its confirmed land impact (LI) or a valid authored-size measurement from the current session. A previously unmeasured original reserves 64 LI while its cost is unknown. The simulator still decides whether the parcel can accept the real object. A parcel with 64 LI free can start one cold sample. Existing world copies that can provide the appearance directly do not consume a new temporary reservation.

Starting Make Live gives publication priority for new work. Samples already sent can still provide their appearances when they arrive. A late, uniquely verified sample can become Ready and be removed normally. An ambiguous request retains its warning, and automatic preparation does not rez that original a second time on the assumption that the first copy vanished. The history distinguishes the first candidate update, verified identity, usable appearance, and removal.

The viewer indexes simulator create-selected announcements by their original time. Simultaneous cache and publication receipts share a full-properties query for a candidate UUID. Lost property replies can be queried again. An exact match still needs fresh provenance, ownership, position, and an unambiguous world object.

## Make Live

Make Live can publish eligible local entries alongside an earlier unconfirmed placement, including after reopening a regional draft. A slow submission can continue listening for its own reply while other distinguishable placements progress. A late acknowledgement completes the original journal entry. Unresolved placements retain their markers and reserve capacity. If another local entry would be indistinguishable at that location, it stays local for a later pass. Published and unconfirmed entries are excluded from a new selection or all-local publication.

An outstanding request can yield after three seconds without progress in its current stage. The viewer continues watching it for a late reply. Manual recovery becomes available when the active watch ends. The progress display separates queued, outstanding, and confirmed counts. The debug history records the object name when an entry needs review. The queue can still pause for a parcel-wide capacity or permission failure, a journal write failure, a region change, or a manual stop.

## Controlled comparison

Eight cold inventory originals were run through the offline simulator. Each first world update was delayed by 6–9 seconds, appearance became available 750 ms after identification, and the simulated viewer clock advanced in 100 ms steps. Elapsed time includes removal of all eight samples. Both versions prepared all eight and issued exactly eight removals.

| Parcel capacity and workload | Build 30 | Build 31 |
| --- | ---: | ---: |
| Eight cold originals, 612 LI free | 38.8 s | 11.1 s |
| Peak unanswered samples, 612 LI free | 3 | 8 |
| Eight cold originals, 64 LI free | 70.5 s | 70.5 s |
| Peak unanswered samples, 64 LI free | 1 | 1 |
| 300 measured placements, 600 ms duplicate response delay | 38.5 s | 38.5 s |

The 300-placement run confirmed all 300 distinct roots at their saved positions and rotations. A separate run delayed one inventory update for 18 seconds. Two independent entries confirmed first, then the late reply confirmed the original submission. The timings are simulated and use an in-memory draft journal. Actual simulator response times, parcel accounting, asset streaming and Windows storage contribute to the time on a live parcel.

## Windows verification

Use the [Windows walkthrough](SCENE_BUILDER_33_WALKTHROUGH.md) to compare a cold pack on roomy and constrained parcels, start Make Live while samples are outstanding, and publish a draft containing an unconfirmed marker. For timing comparisons use the same parcel, source mix, poses, sizes and optimized build profile. Measure time to the last visible object separately from time to final confirmation.
