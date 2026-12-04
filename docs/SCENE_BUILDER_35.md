# Scene Builder 35

Build 35 continues the Build 34 source at `e08e988311758242561f59255fa014e3d25a0c84` on the Aurora v0.9.14 base. Its display version is `0.9.14+geed10a210.scene-builder.35`; Windows file and product versions are `0.9.14.35`. The source kit records its exact commit, tree and archive SHA-256 and includes a complete patch from Build 34.

## Picking and keeping your tool

The eyedropper selects an eligible inventory original automatically. A verified source identity wins. Otherwise already prepared or restored templates can distinguish identically named variants; the comparison includes geometry, texture UUIDs, resolved material values, transforms, tint and UV placement. It compares appearance metadata without waiting for texture pixels. Among equally strong candidates, the current pool takes priority, then other Asset Packs, then the remaining inventory. Creation time provides a deterministic fallback, not proof that an object is unmodified. Candidate searches do not rez every matching inventory item or scan every cold disk recipe.

A successful pick in Select enters Place. Place, Line and Brush keep their mode. The explicit picked source disables Random Object. Pending, approximate, unavailable and not-found results have brief feedback without a secondary chooser. A failed pick keeps the old source and tool; the picking click cannot place an object.

Clicking blank ground in Select clears the selection and stays in Select. The panel, bottom strip and contextual shortcuts use one mode transition function. Choosing another tool cancels an unfinished line while keeping its settings.

## Contextual bottom controls

The bottom strip contains Select, Place, Line and Brush with Aurora keycap graphics for their shortcuts, initially **1–4**. The shortcuts are remappable in the existing key bindings settings. Scene Builder consumes them before gestures while it owns the editing context. Text and numeric fields, chat, search, media, modal dialogs and binding capture retain their normal keys.

Eyedropper, highlight visibility and previous/current/next asset controls sit alongside the tool strip. The actual Stand up / Stop flying / Flycam bounds reserve the center. At narrower widths the strips can stack or compact into clear space beside, above or below the Scene Builder window. Asset previews also choose clear space around that window. If an extremely small viewport leaves no usable room, the optional strip or preview stays hidden until space returns; the main panel retains its controls. The controls use Aurora's shared surfaces, Tabler icons and keycap widgets.

An active asset preview rotates for **three seconds**. The small up arrow keeps it open; the down arrow closes it. With Random Object enabled, Brush folder and multi-row pools show all eligible members in a scrollable thumbnail collection. Without Random Object, the preview shows the current object that Brush will repeat. Preparation is limited to visible rows and the bounded pending preview. Geometry and texture decoding use the existing worker pool; rendered stages use Aurora's preview renderer with no GPU readback. Thumbnails reuse verified templates and never request a temporary sample solely for a picture. A not-yet-cached object retains its name and placeholder until its ordinary preview is available.

## Construction measurements and panel layout

Line gizmos label the distances **1–2, 2–3, 3–4**, including the point currently being drawn. These are straight three-dimensional distances between consecutive control points, in metres. They are independent of curved path length. Placement spacing and existing length snapping continue to use the curve. Labels move to avoid each other and are suppressed where the projected geometry is too small to read.

The reference review used the official [Cities: Skylines II Road Tools feature](https://www.paradoxinteractive.com/games/cities-skylines-ii/features/road-tools), which documents stepwise construction guides, snapping and numerical slope feedback. Aurora's consecutive-control-point measurements implement the requested behavior; this is not a claim that every Cities II curve label has the same meaning.

The four main tool buttons share the available width. Line type and Snap controls each occupy a row; labels begin with **Snap**. Object spacing sits with the Line controls below the type selector. Brush radius, minimum spacing and samples share a compact row. Random rotation and scale controls sit beside their values. Include Subfolders has subordinate spacing and styling beside Random Object. The object search text is centered, and the hidden-row action alternates Show/Hide.

The Advanced gear is on the Placement heading. Ground, Assets and Selection groups hold the less frequent options. Prefer stable ground starts enabled. Resize capability is checked automatically for the active source; locked transforms are disabled with a reason instead of a manual check button. Clear draft and Make Live remain at the bottom, equally sized, with danger and primary styling and confirmations. Routine explanatory status text is kept out of the main editing flow; pending work and actionable failures retain compact feedback.

## Progressive preview caching

A verified preview becomes usable once geometry, bounds, complete face assignments and required material definitions are ready. Cosmetic base-color, normal, specular and emissive pixels can stream afterward. Sculpt image data remains a geometry dependency. An unresolved face assignment is still distinct from a known texture UUID whose image has not downloaded.

The same rule applies to fresh samples and verified disk recipes. A temporary sample can be removed once its geometry and appearance references are captured, freeing its land impact while textures continue by UUID. Existing local copies update in place as images and transparency classification improve. Cosmetic streaming does not require a new sample or replace placements. Ambiguous older recipes still require verification under the existing cache rules.

## Parcel review and Make Live

The draft review groups additions by their saved simulator root position. Each parcel shows current usage, the draft addition and projected usage against its allowance; parcels sharing the same owner in a region also share a separately tracked regional pool. Merely setting an object's group does not make it group-owned. Unknown land impact remains unknown, and scaled copies require a usable size-specific reading.

Affected draft objects are highlighted when their shared owner pool is over capacity. A parcel's proportional allowance is shown separately: crossing that allowance alone is not treated as an exhausted regional pool. Missing/stale data and unavailable estimates remain distinct from a known overage. The detail view can select affected local placements. Make Live reviews its exact selected/all scope and never silently removes blocked rows to publish a subset. Missing or stale parcel data, denied building rights, known pool overages and unsupported region destinations block submission. Unknown object LI and possible auto-return produce explicit warnings; unknown LI does not count as zero, and the publisher retains its existing measurement, headroom and per-object admission checks. Entry checks remain active when a rezzed object moves. Queue reservations reconcile with received server counts instead of being added twice. Unconfirmed earlier publications keep the affected pool's projection provisional until resolved, including recovered records whose destination pool is not yet known.

## Validation

The [Scene Builder workflow](../.github/workflows/scene-builder.yml) validates pushes to `feature/arrange` on Windows with the repository's CI profile, full workspace Clippy and tests. A parallel job uses the Windows kit's default Dev build and records the exact commit in `BUILD-INFO.txt`. Its artifact is uploaded only after executable, version, packaging and startup-stack checks pass; the separate validation job must also be checked before treating the build as tested. This is an experimental Dev package, without release signing or a release tag. Use the source kit's Release launcher for performance comparisons.

A dependent offline layout job downloads that exact Windows package and captures the local Scene Builder fixture at 800 × 560 using software Vulkan. Its temporary runtime records the package and driver hashes, installed driver versions and selected adapter. The script is restricted to disposable x64 GitHub-hosted runners. It temporarily registers the signed Mesa package's driver through the Windows Vulkan discovery key, because elevated processes ignore the environment-only driver override, and removes its own registration afterward. Existing registrations and the downloadable package remain intact. The fixture opens at frame 300; the requested capture is frame 320, with a ten-minute process limit. Screenshot diagnostics are a separate artifact, including on failure. A successful capture still requires visual inspection and provides no live-grid, interaction or performance verdict.

Automated validation and the Windows source-kit manifest are recorded with the delivered build. Live simulator behavior and Windows rendering require resident testing. The [Build 35 walkthrough](../tools/arrange-windows/TRY.md) covers tool keys versus gestures and typing, eyedropper variants, cold/warm progressive textures, mixed parcels, resize permissions, confirmation actions and toolbar placement around Stand up.

### Local preflight

The initial Build 35 Linux preflight passed formatting, production-binary Clippy and all 28 translation catalog tests with the pinned Rust 1.100 toolchain. The lint command was `cargo clippy --workspace --bins --locked -j 1 -- -D warnings -A dead-code`; the final allowance covers the repository's Windows-only helpers on Linux. Script parsing passed under PowerShell 7. Windows PowerShell 5.1 parsing, all-target Clippy and the full workspace test suite are separate checks in the Windows workflow above. A local all-target lint attempt ended during the large viewer test compilation without a compiler diagnostic, so it is not recorded as a passing check.
