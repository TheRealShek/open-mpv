# Kina — Requirements

[../CONTEXT.md](../CONTEXT.md) defines the product language and boundaries.
This document contains only behavior and quality promises that can be verified.

## Delivery direction

Work proceeds in this order:

1. make the existing Viewer's safety, correctness, performance and
   documentation promises demonstrably true;
2. add the Explorer without regressing the Viewer; and
3. plan an image-only Edit mode separately before implementing it.

Video editing, frame stepping, slideshow automation, multiple windows, X11
support and Flatpak distribution are not in the current direction. They require
new product decisions rather than incidental implementation.

## Functional requirements

### FR-1 — Opening media and workspace

- **FR-1.1 / FR-1.6** Every entry point uses the same typed open actions: command line, desktop
  Open With, drag-and-drop, single-instance activation and in-app choosers.
- **FR-1.2 / FR-1.3** Opening a supported file enters the Viewer with its containing folder as the
  Navigation set. Opening a folder enters the Explorer for that folder.
- **FR-1.5** Starting without a path shows an empty Workspace with accessible Open File
  and Open Folder actions. Cancelling a chooser changes nothing.
- **FR-1.4** Missing, unreadable, unsupported or corrupt direct targets show a clear
  in-window error. Routine failures never crash or silently close the app.
- **FR-7.1** One active Workspace is reused by later activations. Multiple windows are
  not part of the current product.

### FR-2 — Supported local media

- **FR-2.1–FR-2.4** Images include the formats supported and registered by the installed Glycin
  loaders, including JPEG, PNG, WebP, AVIF, HEIF/HEIC, JPEG XL, TIFF, SVG, GIF
  and animated WebP/APNG. Orientation metadata is respected.
- **FR-10.1 / FR-10.2** Videos include MP4, MKV, WebM, MOV and AVI through installed GStreamer
  plugins. Images and videos are equally central Local media.
- **FR-2.1 / FR-9.1** Static extension filtering, desktop MIME registration, installation
  dependencies and tested decoder support remain aligned.
- **FR-10.7** Local SRT and WebVTT files may attach to video but never enter the Navigation
  set.

### FR-3 — Navigation set

- **FR-3.2** The Navigation set is the supported images and videos in one folder, in one
  shared order. It is never split by media type.
- **FR-3.2 / FR-3.3** Natural case-insensitive filename order is the default; modification-date
  order, reverse order and wrapping are configurable.
- **FR-3.1 / FR-3.3** Next, Previous, First and Last use the same typed actions from keys, controls
  and gestures. Reaching an end without wrapping gives subtle feedback.
- **FR-3.4 / FR-3.5** Folder additions, removals and renames update the set while preserving the
  logical current item. Explicit Trash of the current item lands on its nearest
  remaining position rather than the first item. External disappearance of a
  displayed static image retains one in-memory snapshot until explicit navigation,
  another open or close. The live set still updates, with no selected source for
  the snapshot. Show a brief "Source moved or removed" message and disable Trash,
  Rotate Save, trash Undo and external handoff. Recreating the old path never
  reattaches the snapshot. Same-folder supported renames follow their known new
  path. Animated images, SVG and video keep the normal replacement/empty behavior.
  Retention never creates disk state or an image history.
- **FR-3.5** External image content changes, additions/replacements, removals and
  renames invalidate affected cached images and pending decodes as soon as
  their monitor events arrive, before asynchronous metadata queries complete.
  Superseded decode successes cannot repopulate the cache. In-place change and
  completed-change notifications coalesce through one 100 ms quiet-period timer
  for the current image; neighbor edits invalidate without moving the selection.
  Refresh reloads the current image with the normal view reset and clears
  transient Quick Markup. Animation and SVG work for the old contents is rejected.
  Navigation, folder replacement, clearing and shutdown cancel deferred refresh.
  Content notifications do not restart video playback. The static-image retention
  rule above applies to external removals, including delete/recreate races.
  A reported rename moves known entries to their new logical path immediately,
  retaining provisional metadata until the destination query completes. Reload
  waits for validation. Later deletion, another rename, source recreation or
  destination replacement supersedes the appropriate destination query without
  losing the logical selection.
- **FR-2.5** Directly opened broken media shows its error; navigation may skip broken
  items with bounded work and must never loop forever.

### FR-4 — Viewer

- **FR-2.1–FR-2.3** The Viewer renders still images, animated images, sharp rerendered SVG and
  video through one visual surface.
- **FR-4.1 / FR-4.3 / FR-4.7** Images fit down to the window without being enlarged by default. Video may
  fit up or down. Actual size maps one media pixel to one physical pixel at
  HiDPI and fractional scales.
- **FR-4.2–FR-4.4** Zoom spans at least 5%–2000%, anchors pointer and pinch input correctly, and
  supports pan, fit, actual size and quarter-turn view rotation.
  Primary-button canvas drag pans whenever the displayed image or video
  overflows either viewport axis; otherwise it leaves the view and window
  unchanged. Middle-button canvas drag moves the frameless window at any zoom,
  including during Quick Markup, without changing zoom or drawing. In fullscreen
  a middle drag does not move the window or change zoom. A middle-click without
  dragging toggles fit/actual size on release. Primary-button resize borders
  and Quick Markup drawing take priority when a primary drag starts.
  Clicks still reach double-click fullscreen. Once a pan owns a drag, changes
  to zoom cannot transfer it to window movement; release, cancellation or
  media replacement ends that pan. Pannable canvas shows a grab cursor,
  changing to grabbing during a pan. Controls retain their ordinary pointer;
  idle grab feedback respects `hide-cursor`, while active grabbing stays visible.
- **FR-4.5 / FR-4.6** Navigation resets the view; resize preserves fit or manual zoom semantics.
  Pan state is clamped for both pointer and keyboard input so no hidden
  overshoot accumulates. Reversing a drag at any edge moves immediately,
  including after zoom, rotation or fractional scaling.
- **FR-2.2** Animated images play automatically and loop. Space and a contextual control
  pause or resume them without restarting the animation. Pausing holds the current
  frame and stops repeated decode/upload work. Window suspension is independent
  of user pause; restoring the window never overrides it. The contextual button
  reflects playback state, and toggling flashes “Paused” or “Play”.
- **NFR-1.3 / NFR-3.3** Async decode, animation, SVG and metadata results apply only to the media
  generation that started them. SVG zoom rerenders have one active request and
  one replaceable pending request across media changes. A newer view request
  invalidates older results immediately, including during its debounce delay.
  Navigation, source invalidation, clearing and shutdown discard pending SVG
  work and reject its results. An obsolete active render keeps its slot until
  completion because cancelling the shared Glycin image would invalidate cache
  reuse. Each requested dimension is limited to 4096 pixels.

### FR-5 — File, clipboard and editing safety

- **FR-5.1 / FR-5.2** Trash immediately moves the current item to freedesktop trash and offers a
  short Undo. Trash is unavailable while a destination is loading, when the
  displayed pixels may still belong to the previous file. Show a loading message
  during this interval. Undo resolves mount-relative paths from both
  `.Trash/<uid>` and `.Trash-<uid>` against the mount root. Undo never overwrites a path recreated
  after deletion and never mutates an unrelated folder or media generation.
  Retain the exact trash entry from the completed operation; never choose a
  version by original path or deletion date, including equal timestamps.
  Claim the payload into private staging on the trash filesystem and verify
  its identity before moving it to the destination. Missing or replaced
  entries fail safely without falling back to another version. Return a
  claimed entry to Trash on failure without replacing concurrent entries. If
  that rollback conflicts, preserve the staged payload and report its location.
  If a successful move cannot identify its exact entry, report that Undo is
  unavailable and direct the user to restore it using Files.
  A failed video Trash restores the captured position, playback rate, playing
  or paused state, and transport controls only while the originating media
  generation remains current. Navigation, reopen, monitor-driven replacement
  and shutdown prevent that recovery from changing newer media.
- **FR-5.3 / FR-5.4 / FR-5.5** Explicit rotate-save supports only editable static images. JPEG remains
  lossless; every save path is atomic and preserves either the complete old or
  complete new file across interruption. Replacement preserves the source
  owner, group, Unix permissions, access time and `user.*` extended attributes;
  modification and change times reflect the explicit save, while security and
  system attributes follow the filesystem's replacement policy. Before the
  asynchronous edit starts, capture the source device, inode, size, nanosecond
  modification and change times, and the destination path entry. Recheck the
  open source and destination immediately before replacement. Reject detected
  edits, replacements or removal without installing the staged result, and
  explain that the user should reopen the file before retrying. This metadata
  check does not eliminate the final check-to-replacement race with external
  writers.
- **FR-5.6** No source media changes automatically. Current source writes are limited to
  explicit Trash, Restore and Rotate Save.
- **FR-5.6** Copy creates no file. In Viewer it copies a static image, intrinsic-size SVG
  or current animated-image frame with view rotation but without zoom, pan or
  chrome. Video-frame capture is outside the current direction.
- **FR-5.7** Future Edit mode begins with images only. Editing sessions remain transient
  and reversible until an explicit commit; Save a Copy is primary and Replace
  Original is a separate explicit action. Detailed editing operations require
  a later requirements decision.

### FR-6 — Window and interaction

- **FR-6.1 / FR-6.2** Media fills one frameless dark Workspace. Contextual chrome appears on
  pointer movement or focus entering its controls, stays for hover/open menus,
  keyboard focus within the chrome or focused modes, and hides after the
  configured delay once those holds end. Tab and Shift+Tab reveal controls
  before they can be used. Before a focused control is hidden or disabled by a
  media, mode or layout transition, focus returns to the media view.
  Focused controls receive native activation and adjustment keys before Viewer
  shortcuts, including Space/Enter for buttons and arrow keys for the seek slider.
- **FR-6.2 / FR-6.5** Viewer, Explorer and future Edit mode use Progressive disclosure rather than
  permanent advanced toolbars.
- **FR-6.5** The still-image More menu has six top-level rows: Open File,
  Open Folder; File, View, Navigate; Keyboard Shortcuts, with separators between
  those groups. File contains Show in Files and Open With; View contains Fit to
  Window and Actual Size; Navigate contains First File and Last File. Submenus
  are at most one level deep. Rotate Left, Rotate Right and Quick Markup remain
  in the existing toolbar and right-click menu, without More-menu duplicates
  or a wider toolbar. Quick Markup retains its static-raster availability rule.
  Contextual video Audio Track and Subtitles entries remain available under
  FR-10.7/FR-10.8. Both menus use the same typed actions, availability rules and
  configured shortcut display.
- **FR-6.5 / NFR-6.2** Every command is keyboard reachable, rebindable and routed through the typed
  action layer. Direct manipulation gestures may manipulate the view directly;
  command-equivalent clicks use the action layer.
- **FR-6.3 / FR-6.4 / FR-6.6** Fullscreen, compositor-owned move/resize, edge cursors and pointer hiding
  work natively on Wayland. Initial media size is 100% in physical pixels,
  capped at 85% of the compositor-provided bounds for the window. These
  exclude shell-reserved space where the platform exposes usable bounds;
  the window's monitor geometry also limits sizing when available. Placement
  remains compositor-owned. Subsequent media reuses the window size; the
  initial media may resize once after loading or preroll supplies its dimensions.
- **FR-6.7** Escape unwinds the active draft, focused mode, Explorer destination and
  fullscreen before closing. Quit closes immediately and leaves no process.
- **NFR-5.2** A generated help surface documents every active action and binding.
  It stays within the viewport, wraps long configured shortcuts and scrolls
  with pointer or keyboard in small windows and with large text. Opening help
  focuses its scrollable surface; Tab stays there. Dismissal restores the
  previous usable control, or the media view if that control is unavailable.

### FR-7 — Single application workspace

- **FR-7.1** The permanent application ID is `io.github.TheRealShek.Kina`.
- **FR-7.1** GTK application activation provides one process and one active Workspace.
  Opening another path replaces the current media and raises the Workspace once,
  before asynchronous scan or decoding completes. Startup and deliberate activation
  also present it. Background monitor updates, decode completion, video preroll,
  errors and empty-folder transitions never request activation or change workspace.
- **FR-7.2** Multiple windows or side-by-side comparison require a future product
  decision and must not be introduced accidentally.

### FR-8 — Configuration and Preferences

- **FR-8.1** The canonical optional config is
  `~/.config/kina/kina.conf`, using `key=value` lines and whole-line
  `#` comments. Only when absent, read the legacy file described in
  [Configuration](CONFIGURATION.md). Documented configuration examples must parse exactly as shown.
- **FR-8.2** Supported settings include background, sort, reverse, wrap, initial fit,
  overlay delay, pointer hiding, video looping, volume, fullscreen, subtitles,
  video previews, cache policy and typed keybindings. `none` removes a default
  binding. Handoff actions are listed in [Configuration](CONFIGURATION.md#available-actions)
  and generated help.
- **FR-8.3** Unknown or malformed content warns on stderr and never prevents startup.
  A missing config uses defaults quietly; other read failures report their cause
  and use defaults. Overlay delay must be finite and fit the GLib timer range
  documented in [Configuration](CONFIGURATION.md); invalid values retain the
  previous value or default.
- **FR-8.4** Preferences is a later graphical wrapper over this same file for common
  settings. Changes apply immediately through atomic updates while preserving
  comments, ordering, keybindings, advanced settings and unknown content.
  Preferences never creates a second settings store.

### FR-9 — Desktop and native distribution

- **FR-9.1 / FR-9.2** The desktop entry, icon, AppStream metadata and MIME associations identify a
  local-media viewer and remain aligned with supported formats.
- **FR-9.3** Native packages are preferred. The verified GitHub RPM remains the initial
  path; Copr is the next Fedora update channel, followed by evaluation of the
  official Fedora repository.
- **FR-9.4** An environment is called supported only after its complete automated,
  packaging, performance and human desktop checks pass. Fedora GNOME/Wayland
  is the Reference environment; community native packages elsewhere are
  welcome without implying official support.
- **FR-9.5** Packaging never changes default applications without an explicit user
  choice and never adds an in-app updater.

### FR-10 — Focused video playback

- **FR-10.1 / FR-10.2** GStreamer initializes only when the first video opens. Videos stream on
  demand, never enter the decoded-image cache, and release playback resources
  when an image is shown or the Workspace closes.
- **FR-10.3 / FR-10.4 / FR-10.4a / FR-10.5** Contextual controls provide play/pause, accurate seek and scrub, duration,
  volume/mute, looping and 0.5×–2× pitch-preserving playback presets.
  The seek slider is named "Playback position" and exposes elapsed time and
  duration as accessible value text, including the scrub target while dragging.
  A new video or unavailable duration exposes "Duration unknown" rather than
  stale values from the previous video.
- **FR-10.7** Embedded and local SRT/WebVTT subtitles support Automatic, Off and track
  selection. External attachment is local, non-modal and forgotten on
  navigation. Attachment accepts only readable regular files, including symlinks
  to regular files. Files rejected by validation leave playback unchanged.
- **FR-10.8** Audio-track selection appears only when a video contains multiple tracks and
  remains in the secondary menu rather than normal transport chrome.
- **FR-10.1** Compatible installed hardware decoding is preferred using a policy verified
  on the Reference environment; unsupported streams may fall back to installed
  software decoding. Requirements do not mandate one vendor backend.
- **FR-10.6** Missing codecs, refused seeks/rates and subtitle errors are normal in-window
  errors. Immediate and queued seek refusals show a brief message and reconcile
  progress with the pipeline position. If seek completion is missing for 1.5
  seconds, discard both the running target and queued scrub/rate request, report
  the timeout, and query actual progress again, even with controls hidden.
  Navigation and close cancel pending seeks and their feedback.
  Refused playback state changes never report success, and replacing
  media requires the old pipeline to finish stopping. Playback failure never
  crashes the app. Technical causes belong in diagnostics; user messages use
  plain language.
- **FR-10.9** Frame stepping, playlists, network playback, subtitle downloading and video
  editing are outside the current direction.
- **FR-10.10** Playing video inhibits compositor idle blanking and locking where
  the desktop supports it. Pause, natural end, navigation away, playback failure
  and close release that inhibition. A session API reporting success is
  insufficient if the compositor does not honor the request.

### FR-11 — Quick Markup

- **FR-11.1 / FR-11.2** Quick Markup is available only for decoded static raster images and is
  deliberately entered through the typed action layer.
- **FR-11.3** Box and Arrow use image-relative coordinates and remain attached through
  fit, zoom, pan, resize, rotation and fractional scaling.
- **FR-11.2 / FR-11.4** Its focused toolbar exposes tool choice, Undo, Clear, Cancel and Copy while
  blocking navigation and source-changing actions. View manipulation,
  fullscreen, resize and Quit remain available.
- **FR-11.5** Shape count and undo history are bounded. Preview and Copy share drawing
  behavior.
- **FR-11.6–FR-11.8** Copy publishes the complete native-size annotated image with view rotation,
  then exits on success. Quick Markup never writes a file or persists a
  session.

### FR-12 — Explorer

- **FR-12.1** Opening a folder enters a virtualized grid for that folder only. Explorer
  has no directory tree, recursion, library, catalog or multi-selection.
- **FR-12.2** The complete lightweight folder list is enumerated off the GTK thread and
  sorted before presentation. Preview loading is progressive: only visible
  items and a small nearby scroll buffer materialize decoded textures.
- **FR-12.3** Every tile shows filename and a corner Media-type badge. Images use static
  thumbnails; videos use a static representative frame by default.
  `video-previews=no` performs no video-frame decoding and shows a neutral tile
  with the video badge instead.
- **FR-12.4** Standard freedesktop thumbnails are reused on disk. Explorer working memory,
  preview jobs and decoded textures are strictly bounded independently of
  folder size; leaving Explorer cancels work and releases its textures.
- **FR-12.5** The first item is selected and keyboard-focused without opening it. One
  click selects; double-click or Enter opens Viewer. Trash and Undo use the
  same actions as Viewer.
- **FR-12.6** A transient Filename filter has no index or persistence. Opening a filtered
  result temporarily narrows Next/Previous to those results until the filter
  is cleared.
- **FR-12.7** Opening an item preserves the Explorer session as a Back destination,
  including filter, selection and scroll position. Back or Escape returns to
  it.
- **FR-12.8** Preview failure shows a stable fallback tile and never blocks browsing.

### FR-13 — Information and handoff

- **FR-13.1** A deliberately opened read-only Info panel shows relevant facts already
  available from the filesystem or media pipeline and gathers expensive
  metadata lazily. It is not permanent chrome or a raw metadata dump.
- **FR-13.2** Viewer More/right-click actions Show in Files and Open With reveal
  the current source file in its containing folder or always ask which installed
  application should open it. Open With requests writable access within existing
  permissions; it never changes permissions or saves pending view rotation.
  Handoff leaves navigation, media, video and animation playback unchanged.
  Both actions use the typed command policy, are rebindable and appear in help.
  They are disabled during Quick Markup and while the one allowed handoff request
  is pending, but remain available for existing files that fail decoding.
  The source path is captured at invocation; navigation cannot retarget a pending
  request. Target checks and launch are asynchronous. Missing targets and launcher
  failures produce non-modal messages identifying the original target; cancellation
  is silent and shutdown cancels pending work. Selecting Kina itself follows
  ordinary single-instance activation. External editor saves use FR-3.5 image
  refresh; handoff adds no video reload or playback restoration behavior.

## Non-functional requirements

### NFR-1 — Performance and bounded work

- **NFR-1.1 / NFR-1.2** Reference targets remain: cold launch to a typical 12 MP JPEG within 300 ms,
  warm/single-instance open within 100 ms, and common cached-neighbor
  navigation within 100 ms.
- **NFR-1.3** Decode, folder enumeration, metadata and file operations never block GTK's
  main loop. Input, resize and quit remain responsive for huge or broken media.
- **NFR-1.3** Video sink initialization runs on GTK before streaming begins, including
  pipeline reuse and subtitle recovery, so transport controls cannot deadlock
  against sink setup waiting for GTK. Stopping or failed startup releases the
  prepared sink as well as the pipeline.
- **NFR-1.3** Viewer folder scans (including target resolution and date-sort metadata)
  and automatic subtitle discovery run off GTK. Each has at most one active
  worker, including cancelled work, and one pending request replaced by the
  newest request. Superseded results are rejected; shutdown cancels both queues.
  Subtitle results also belong to the current navigation generation and are
  reused for pipeline replacement and playback. Cheap filename filters precede
  metadata queries. Cancellation cannot interrupt an operating-system call
  already waiting on storage; its worker slot stays occupied until it returns.
- **NFR-1.3 / FR-10.7** Manual subtitle validation opens files off GTK with
  nonblocking flags and checks the opened descriptor to reject special files.
  It has one active worker, including cancelled work, and one replaceable pending
  request. Navigation and shutdown cancel attachments; only the latest request
  for the same video and navigation generation may update playback or show an
  error. Cancellation cannot interrupt a filesystem call already waiting on
  storage and never releases its worker slot early. GStreamer subsequently
  reads the subtitle path, so validation does not pin its contents against
  external changes.
- **NFR-2.1 / NFR-2.1a** The displayed image may exceed a cache budget, but all additional decoded
  media is bounded by checked byte and count limits. Charge the actual retained
  first-frame buffer length, including high-precision pixels and row padding.
  This cache budget excludes displayed/working frames, decoder processes and
  working memory, GPU copies and library overhead; it is not a total PSS cap.
  A zero neighbor budget
  retains no neighbors. Installing a folder releases cached images outside that
  directory, including the previous foreground entry; same-folder opens retain
  useful cache hits. Empty and error presentation releases all cached images
  without discarding the Navigation set or Trash Undo state. Cancelled decode
  completions cannot restore released entries. A detached static snapshot keeps
  only its displayed image, releases cached neighbors and cancels pending decoding.
  Navigation, another open and close release that snapshot.
- **NFR-1.3 / NFR-2.1b** Viewer first-frame decoding has at most two active jobs,
  including jobs awaiting cancellation, and at most three queued requests
  (the current image and two neighbors). Requests for the same path share
  in-flight work; a neighbor promoted to foreground uses the latest destination
  token. Foreground work starts before queued speculation, with at most one
  uncancelled speculative job. Obsolete work is cancelled and its results are
  discarded. Folder replacement, clearing the Viewer and shutdown cancel all
  outstanding requests; source-file invalidation also invalidates running work.
  These are work-count limits, not a byte limit on decoding a single large file.
- **NFR-1.4 / NFR-2.1a** Explorer memory is proportional to its viewport, not folder size. Preview
  concurrency and in-flight work are bounded and stale recycled-cell results
  are discarded.
- **NFR-1.4** Rendering contains no diagnostic I/O. Zoom, pan, playback and overlay work
  target the display refresh rate on the Reference environment.

### NFR-2 — Footprint

- **NFR-2.1** One typical 12 MP image targets at most 100 MB PSS. Measure PSS rather than
  RSS and recheck after startup, cache, pipeline or Explorer changes.
- **NFR-2.1a / NFR-2.1b** Decoded caches, vector shapes, undo records, textures, pipelines, file
  descriptors, threads and loader processes settle after repeated use.
- **NFR-2.3** Binary and bundled assets target 15 MB or less, excluding shared native
  libraries.

### NFR-3 — Reliability, privacy and data safety

- **NFR-3.3** Panics are bugs. Broken files, invalid config, unavailable codecs, malformed
  trash metadata and failed file operations return normal errors.
- **NFR-3.2** Glycin image decoding remains sandboxed. Video decoding remains in-process
  through the native GStreamer stack.
- **NFR-3.1** File replacement and generated cache entries use safe, atomic writes and do
  not follow predictable attacker-controlled temporary paths.
- **NFR-2.2** Kina has no account, telemetry, network media, background service or
  persistent library. Standard desktop thumbnails and explicit config/media
  saves are the only accepted persistent state beyond packaging.

### NFR-4 — Native platform behavior

- **NFR-4.1** Fedora GNOME/Wayland is the Reference environment. Fractional scale, HiDPI,
  compositor move/resize, clipboard and desktop portals work without X11
  assumptions.
- **NFR-4.2** Chrome remains readable dark translucent OSD independently of desktop theme;
  viewer controls use a bundled, consistent monochrome icon set, including a
  plain close symbol. Icon shapes and colors do not depend on the desktop icon
  theme. Icons remain clear at normal, HiDPI and fractional scales, with visible
  hover, keyboard focus and disabled states. The canvas uses the configured
  background.
- **NFR-4.3** Viewing works offline, from read-only locations and without source write
  permission. Unavailable writes fail non-modally when explicitly attempted.

### NFR-5 — Usability and accessibility

- **NFR-5.1** Opening, navigation, zoom, playback, Trash, fullscreen and Quit behave
  predictably without configuration or documentation.
- **NFR-5.2** Keyboard and pointer are first-class. Contextual controls expose accessible
  names and the help surface reflects configured bindings.
- **NFR-5.3** Errors, saves and destructive-adjacent feedback are glanceable and
  non-modal. Only leaving a future Editing session with uncommitted changes
  may require an explicit discard decision.

### NFR-6 — Maintainability and verification

- **NFR-6.1** `folder` remains plain Rust without GTK or GIO so Viewer and Explorer share
  one ordering and navigation model.
- **NFR-6.1 / NFR-6.3** GTK's main loop is the only event loop. Async results carry the identity or
  generation needed to reject stale work.
- **NFR-6.2** User commands use one typed action vocabulary. Binding validation, generated
  help, GTK registration, enabled state and contextual dispatch derive from that vocabulary
  and an explicit Workspace-state snapshot. Direct manipulation does not duplicate command
  policy.
- Dependencies require evidence that the Rust standard library, GTK, GIO,
  Glycin or GStreamer cannot provide the behavior safely.
- Automated tests cover decisions, important failures, stale results and
  resource bounds. GNOME/Wayland interaction, performance, hardware decoding
  and packaging receive explicit human or measured verification before support
  is claimed.
