# M3.10 — Native spatial Type-interface Cogs

**Owner direction, 26 December 2026:** pause the Xpra integration. A Syn Type may have zero or more UI interface tools, each represented by a Cog. Implement the first as a native Rust, genuinely three-dimensional directory browser based on MediaSlide. Each native interface instance continues to run as an independent process.

Status: initial M3.10 source contract. The [M3.11 hierarchy extension](m3-spatial-hierarchy.md) supersedes the flat-only scene format for new MediaSlide processes, and the [native reattachment contract](native-launch-recovery.md) supersedes session-only ownership for normal launches. Rust compilation and real rendered evidence for the latest candidate are outstanding. The following are source contracts, not a claim of live Syn registration.

## Semantic association and execution

The candidate [Cog declaration](../interfaces/mediaslide-directory.json) associates proposed `syn://type/directory-listing` with `syn://cog/mediaslide-directory` via `has-ui-interface`. The Cog itself has proposed Type `syn://type/ui-interface`, intended to be a subtype of `syn://type/cog`. These proposed Type IDs are not asserted to exist in the current Syn ontology. The source of truth for a deployed association should be Syn's existing ObjectRelationship graph, not a Wyndlet-owned semantic database. This local descriptor is exported by `--list-interface-cogs`; registering the Types, Cog and relation in Syn and resolving object references against authenticated node/catalog identity are separate work. No Syn service, credentials or Potbot connections are used by this prototype.

A Cog is a tool definition, not the running process or window. The same Cog may be associated with multiple Types and eventually instantiated for different object references. Inherited interfaces can be discovered through the Type DAG, but ambiguity, authority and implementation compatibility must be checked rather than selecting a parent arbitrarily. An association is descriptive, not permission to execute a binary. Future object invocation needs a trusted local executable registry, authenticated read capability for the object/entries, and explicit permission for any write action. A peer-provided descriptor must never select an arbitrary executable or host path.

The current admitted implementation is the fixed sibling `wyndlet-mediaslide` executable. An explicit operator-selected directory is the local prototype input. It is not a Syn object or a remote directory. Wyndlet starts it using the same independent process ownership principle as Xeyes and Minesweeper. The existing Files shell is reused only for this explicitly requested Cog; the static regression fixture is unchanged in ordinary and `--static-demo` sessions. Minimising retains navigation and previews, closing kills the child, reopening launches a fresh instance from the root. No other app process is affected. The executable is built by the existing workspace launcher.

## Native 3D content contract

Raster apps remain supported without changing WYM7/WYE7. The additional bounded `wyndlet-spatial/1` protocol uses a separate inherited pipe. It is a generic declarative scene format, not React, a webview, a flattened app framebuffer or direct GPU sharing. The application controls content layout, identity, colours, thickness and angle; the host owns Bevy meshes, materials, camera, global transforms, lighting, occlusion and ray picking.

- Commands `WYC1`: magic, little-endian u64 scene revision, u32 node ID. All zero fields request the first scene. Thereafter a command targets an actionable node of the current revision. One command in flight, one complete correlated response. Press/release must agree on process epoch, scene revision and node ID. No stale input replay.
- Scene `WYS1`: magic, u64 positive revision, u8 node count (1–40); each node contains nonzero u32 ID, u8 actionable flag, six little-endian u16 geometry fields (x, y, width, height, depth, elevation), i8 yaw degrees, three u8 colour channels, u8 ASCII label length and label bytes, u16 width/height of an optional tightly packed RGBA8 preview and its bytes. Zero/zero means absent. Complete message validation precedes installation.
- The local content volume is 1000×560 logical units, X right, Y down, Z towards the viewer. Solid cuboids have real nonzero depth; bounded yaw and conservative rotated enclosure keep them inside the logical content volume, with small host-controlled offsets for raised labels and preview faces. Rotation of the window applies to the whole content assembly. The normal chrome's layout and resizing still apply.
- Limits: 40 nodes, 56 printable ASCII characters per label, 256×256 preview edges, aggregate 4 MiB preview bytes per scene, 100 logical units of content depth. Bounded command/reply channels, 15-second command deadline, fail closed on malformed frames or disconnection. The renderer gets only labels and bounded RGBA pixels, never a path to load or an untrusted shader/mesh.
- The first renderer supports a flat set of child solids, extruded labels and optional image-textured faces in the window's local coordinate space. True arbitrary scene hierarchies, custom mesh assets, animations, incremental object updates, per-node accessibility/keyboard input, multi-instance generic admission, shared raster/spatial lifecycle registration and GPU resource reuse are future steps. Real depth can cause ordinary inter-window occlusion; it is not flattened to enforce a 2D Z order.

## MediaSlide behaviour

Port the interaction model of [MediaSlide](https://github.com/kieransimkin/react-mediaslide/tree/d60784ba864e1ad8d065f6394c894fe0622fdc01), specifically its documented list, details, thumbnails and slide presentations, shared item selection, and bidirectional pagination. This is an original Rust implementation using the existing MediaSlide behavior as reference, not an embedded copy or import of React code. There is no npm dependency.

- List: compact rows with directory/file distinction.
- Details: filename and bytes, or directory marker.
- Thumbnails: physical 3×2 array of raised cards, actual PNG previews when available, deeper selected card; directory and other file tiles use text and colour.
- Slide: a raised selected-item preview stage and a real angled filmstrip, with previous/next item controls.
- Shared selection across view changes, previous/next pages, explicit Open (enter a directory or show a file's slide), Up (disabled at root), Scan refresh. Page size six. Preview pixels are decoded in the independent process using the already pinned PNG-capable `image` dependency. No shell execution, file editing, moving, deletion, external viewers, networking, or HTML execution.

Local root is chosen by the operator; canonical containment and symlink/reparse-point rejection apply to navigation and previews. Directory scans retain at most 4096 entries, examine at most 16384 records, and report truncation; this is not full server pagination. Sorting is directories first, then case-insensitive display name with exact native name as tiebreaker. PNG reads are limited to 12 MiB, decoder dimensions to 2048×2048, decoder allocation budget to 32 MiB, scaled previews to 256 pixels and cache to 16 entries. Errors or unsupported formats show a labelled card. Native OS names remain internal; current ASCII display is lossy, shortened and uppercased by the existing extruded font. This is application-level read-only behavior, not a hardened OS sandbox or a race-free filesystem security boundary; only invoke the reviewed executable under an appropriate OS account. Future Syn-backed browsing should consume scoped listing data rather than granting direct host filesystem access.

## Try the source candidate

```powershell
.\Run-Wyndlet.cmd --directory "C:\path\to\pictures"
```

```bash
./scripts/run.sh --directory "$HOME/Pictures"
```

Absolute paths are recommended because launchers change working directory to the repository. Directory mode defaults to no persisted layout; a path is never written to the layout store. The operator may supply a named layout explicitly. The Files shell's chrome and dock are labelled MediaSlide. F maximises it, 2 reopens it, and the normal title/resize/rotation controls remain available. Spatial content currently uses pointer activation; the existing keyboard desk controls the shell only.

## Qualification

- `cargo test -p wyndlet-surface -p wyndlet-native-apps --locked` exercises wire validation and browser state.
- `python -B -m unittest discover -s scripts -p test_spatial_app_smoke.py` validates the independent decoder fixtures and actual PNG fixture bytes.
- `python -B scripts/spatial_app_smoke.py --bin-dir target/release` launches the native executable against a disposable directory, verifies ten correlated scenes, genuine PNG bytes, nonzero solid depth, turned nodes, selection, paging, folder/root navigation and rejection of stale input.
- `scripts/gui_smoke.py --directory-preview --record` drives real X11 clicks on projected 3D node centres; captures all four modes, paging, folder navigation, rotated physical geometry, and reopen. Minimisation and close/reopen assertions inspect process identity. Only actual CI outputs count as screenshots/video; mockups do not qualify. Native Xeyes/Minesweeper and static fixtures remain separate regression lanes.

No live Syn registration, Xpra work or release is included. Next: qualify the spatial prototype, then add a reusable hierarchical scene graph, general scene Cog registration/invocation by scoped Syn object reference, and actual Syn directory-listing providers. Keep filesystem access explicit. Extend preview formats, item metadata/detail panel, adjustable thumbnails/spacing and keyboard navigation once baseline behavior is qualified.
