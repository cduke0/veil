# Capture pipeline (veil-capture)

How Veil turns the real screen into the protected stream. Read
[architecture.md](architecture.md) first ("Fail-safe model", "Coordinate
spaces", "Temporal model", "Windows Veil owns"); this doc covers the
implementation in `crates/veil-capture`.

```text
WGC frame pool ──► ring slot (GPU copy) ──► tile diff (compute) ──► temporal model
      │                    │                                             │
      │                    └──► analysis readback (changed areas) ──► AnalysisFrame ──► OCR
      │                                                                  │
      └── holdback: frame F waits the delay ───► compose F (covers + labels) ──► safe
                                                                           │
                                     output swapchain (off-screen window) ◄┤
                                     preview swapchain (excluded)         ◄┘
```

## Modules

Pure, platform-independent, unit-tested:

| Module | What |
|---|---|
| `tiles` | 64 px tile grid, tile bitsets, merging tiles into rects, "is this rect fully covered" |
| `temporal` | per-tile change/verification state, region snapshot history, the cover rule |
| `holdback` | which held frame to show when; ring sizing |
| `delay` | the adaptive stream delay: how long checks take, and the delay that follows from it |
| `coords` | desktop ⇄ source-local mapping (with scale), mapping history per frame, off-screen placement, letterboxing |
| `analysis` | dirty-tile accumulation and capped readback batches; areas sensing asked to have read again whole (`ReadAgain`) |
| `sweep` | settle re-reads of unverified tiles, pacing of moving pictures, refresh bands of stale tiles, OCR round-trip measurement |
| `pace` | games and videos: paced areas mapped to tiles, which tiles are proven pictures and video blocks, when they are read |
| `still` | fresh still detail: what comes to rest on a moving picture (chat, subtitles, a window over a game); the CPU reference of the diff shader's per-pixel still counts |
| `pointer` | which changed tiles the mouse pointer alone explains |
| `motion` | row/column signatures, rigid motion (scrolling) estimation, carrying covers and checked areas along it, the motion log the engine reads |
| `style` | how each type is covered (`CoverStyles`: blur parameters, pixelate strength, solid colour), label colours and layout |
| `highlight_style` | the private overlay's look: `viewer.overlay` → `OverlayLook`, colours per category group, labels, entrance animation, appear tracking, paint ops |
| `overlay_clip` | keeping the overlay off Veil's own windows: Veil windows minus the windows above them (`veil_areas`), per-surface areas, `VeilClip` (live positions, when to ask again, moving) |
| `heads_up` | heads-up notes: the `HeadsUp` note (fixed copy only), card size, placement on a monitor, fade timeline |
| `watchdog` | stall/crash state machine, restart backoff |
| `pick` | click vs drag |
| `reveal_watch` | click to reveal kept honest: `RevealWatch` (id, rect, category, the frame its pixels were read at), when one trips, the covers of tripped ones |
| `stats` | fps over 1 s, smoothed latency, dropped frames; capture and compose time p50/p95 over the last 128 frames; how long a "checking" cover was on the output (`PipelineStats::checking_ms`), for the engine's performance meter and stream reports |
| `source` | source-id parsing, monitor selection |

Windows only (`src/win`): `device` (D3D11 + D2D + DWrite), `capture` (WGC),
`diff` (tile diff compute shader: changed pixels, still detail and motion
signatures per tile), `gfx`/`shaders` (passes), `cover` (draws
one cover of a style over its rect), `highlight_paint`
(executes the overlay's paint ops with Direct2D), `overlay` (the overlay's
DirectComposition surfaces, live window bounds), `heads_up` (the note window
and its card), `text` (labels, cards), `swap` (flip-model swapchains),
`readback`, `ui` (all windows, pick mode), `pipeline` (compose thread),
`mod.rs` (public handle, supervisor).

## Threads

| Thread | Owns | Notes |
|---|---|---|
| `veil-capture-ui` | every Veil window, the pick-mode keyboard hook, the black-out swapchains (own small D3D device) | only pumps messages; commands arrive as `WM_APP` posts plus a shared "desired state" |
| `veil-capture-compose` | the D3D11 device and immediate context, WGC session, ring, temporal model, compositor, output/preview swapchains, analysis readback | event-driven: wakes on frame arrival, commands, or a high-resolution waitable timer; at least every 50 ms |
| `veil-capture-watchdog` | the compose thread's `JoinHandle` | heartbeat watchdog; restarts a crashed compose thread with backoff (250 ms … 10 s) |
| WGC workers | – | the `FrameArrived` handler only sets an event |

The engine's calls (`submit_regions`, `mark_verified`, `start_capture`, …)
go through an unbounded command channel to the compose thread, so nothing is
ever dropped. `start_capture` waits for the compose thread's answer.

## Frame flow and timing

1. **Capture.** `CreateForMonitor`/`CreateForWindow` via
   `IGraphicsCaptureItemInterop`, free-threaded frame pool (3 BGRA buffers),
   cursor on, `IsBorderRequired = false` (best effort). The frame's content
   box is copied (GPU→GPU) into a free **ring slot** and the WGC frame is
   released immediately. The frame gets the next `FrameId` (monotonic for the
   process's lifetime, across source switches, restarts and pipelines: the
   engine releases capture while idle and builds a new pipeline later, and a
   late check of an old pipeline's frame must never land on a new frame of
   the same number) and a capture time converted from `SystemRelativeTime`
   to the engine clock.
   **Frame cap.** `performance.maxFps` (`PipelineOptions::frame_interval_us`,
   default 60) is given to Windows as the session's `MinUpdateInterval`, so
   the system compositor itself produces fewer frames and always the newest
   content: the frames in between cost no copy, no diff and no compose.
   Where Windows can't do that (before 11 24H2), a frame that arrives less
   than 0.8 of the interval after the previous one waits (a newer one
   replaces it) and is taken in when the interval is up, so the last frame
   of a burst is never lost. 0 follows the display.
2. **Change detection.** A compute shader compares the slot with the previous
   kept frame, one 16×16 thread group per 64×64 tile, and writes a changed-pixel
   count per tile plus the frame's motion signatures (see Motion). That buffer
   (516 B/tile, ~1 MB at 4K) is copied to one of 8 staging buffers and mapped
   when ready (`DO_NOT_WAIT`). Before frame *F* is composed, every diff up to
   *F* is resolved (waited for if needed), so the temporal model never misses
   a change or a move.
3. **Holdback.** Frame *F* is due at `captured + delay`, where the delay is
   `holdbackMs` or the adaptive delay (below). The loop sleeps
   on the timer until the next due time and shows frames in capture order at
   the source's cadence. If several are due at once (presenter late), the
   newest is shown and the older ones count as dropped.
4. **Compose.** Covers for *F* come from the temporal model (below), mapped to
   source-local pixels with the mapping recorded for *F*. The slot is copied
   into `comp`, each cover is drawn over exactly its rect, labels are drawn
   with Direct2D on `comp`'s DXGI surface, and only then is `comp` copied into
   `safe`. A failure anywhere leaves `safe` untouched.
5. **Present.** `safe` (or a card, or black) is drawn into the output
   swapchain (pixel-exact when sizes match) and, letterboxed, into the preview
   swapchain. `Present(0, 0)`: never blocks the loop on DWM. When the covers
   of the frame on the output change (a late detection or check, a new style)
   and no newer frame is due, that frame is composed again, so a static
   screen doesn't keep stale covers until something else changes.

What the output shows, in priority order: black if the UI thread is broken
or protection is off past the time the engine gave
(`Pipeline::set_uncovered_until`: a stuck engine can't keep a stream
uncovered; cleared through the command queue, after the snapshot that
covers again);
panic → last `safe` frame (`freeze`) or black; paused → pause card; no
capture or no composed frame yet → black standby card; otherwise composed
frames. Cards are re-presented every 500 ms.

The pause card shows `pause_text` (title) and `pause_detail` (a smaller line)
centred on black. With the user's picture (`PipelineOptions::pause_image`,
loaded by the engine) the picture fills the card as large as fits, centred on
black, and any text sits on a dark band along the bottom
(`pause_image::card_layout`, unit-tested). Empty text with a picture shows the
picture alone; with neither, the card says "Be right back"
(`pause_card_text`). The picture is a Direct2D bitmap made once per picture.
`pause_image` also holds the limits and the WIC decode/encode the engine uses
to check and store pictures (`win/image.rs`): only PNG, JPEG, GIF and BMP, each
with Windows' own decoder for the format its first bytes name, at most 16,384
px a side and 25 million pixels before shrinking to fit 1920x1080.

**No safe frames before the policy speaks.** After `start_capture`, frames are
held but not shown until the first `submit_regions` arrives; then the newest
held frame is composed immediately. Snapshots from a previous source are
dropped on `start_capture`.

### Adaptive delay

`stream.adaptiveDelay` (on by default) lets the delay move between
`holdbackMs` (`PipelineOptions::holdback_ms`) and `stream.maxDelayMs`
(`max_delay_ms`, default 400, at most 1000), so a check that takes longer
than the hold-back (a busy PC, OCR of a long page) still lands before its
frames go out, instead of those frames leaving unverified. Off, or with both
equal, the delay is fixed at `holdbackMs`. It costs no work: it only changes
when frames are shown, never how often anything is read.

- **What it measures** (`delay::AdaptiveDelay`). When a batch of changed tiles
  is sent for reading, the compose thread notes the capture time of the frame
  that first showed the oldest of those changes (`Sweep::pending_since`, from
  `TileTimes::shown_ms`; moving-picture tiles left out, since they're paced on
  purpose). When that check lands (`Command::Verified`), the wait is now minus
  that time: how long content sat on screen before Veil knew what it was.
  Refresh re-reads aren't measured (that content was checked before).
- **The target** is the 90th percentile of the waits from the last 10 s (at
  most 128) plus a 12 ms margin, clamped to the two limits. One slow read
  among many fast ones doesn't move it; with fewer than 3 waits the
  second-slowest counts. Without any waits (nothing changing) the delay holds
  where it is.
- **How it moves.** Up at once toward the target, at most 250 ms per second,
  so the picture slows down smoothly instead of jumping. Down only after the
  target has stayed lower for 3 s, at 100 ms per second, so it doesn't saw up
  and down with every check. Frames already waiting keep their capture times:
  a longer delay just shows them later, a shorter one shows the due ones at
  once (several due at once are presented newest first, as above).
- **Never past the ring.** The delay is capped at what the frame ring can
  hold at the current capture rate (slots minus two, times the gap between
  frames). At 1080p that's about a second at 60 fps; at 4K/144 Hz, about
  150 ms.
- **Seen by the engine.** `PipelineStats::delay_ms` is the delay in use
  (`Status.latencyMs` includes it). Stream reports note the setting and the
  longest delay reached, and classify a near miss against the delay in use
  when its check came back, never below `holdbackMs`.

The stream's sound isn't delayed (see
[discord-integration.md](discord-integration.md)), so it runs ahead of the
picture by the delay in use.

## Temporal model

Implements architecture.md exactly, with two conservative details:

- Per tile: the frames it changed at (up to 48) and the frames a check
  covered (up to 16). A change starts an *epoch* (frames with the same
  content). A tile is verified for frame *F* only if a check landed inside
  *F*'s own epoch: a check of a later frame never vouches for content that
  had already changed by then. Frames before the oldest remembered change
  are unverified, so forgetting history (cap or `prune`) only over-covers. A
  change reported late splits the epoch it lands in.
- Snapshots for frame *F*: the newest with `frame ≤ F` (by stamp, ties by
  arrival), every snapshot with `frame > F`, **and** any snapshot with
  `frame ≤ F` that arrived *after* that newest one (a slow OCR result
  landing after a live UIA snapshot can't be masked by it).
- `mark_verified` only verifies tiles fully inside the union of the given
  rects; desktop→local mapping rounds *inward* for verification and *outward*
  for covers.
- **Vouching** (`Pipeline::vouch(at_ms, rects)`): the browser extension's
  word for a page's text area, as the page was at `at_ms` (engine clock).
  It verifies, like a check, the newest frame captured at or before `at_ms`
  in the tiles fully inside the rects, so the epoch that frame is in counts
  as checked, earlier and later epochs don't. Tiles that are then checked
  as of the newest frame stop waiting for the extension (`Sweep::vouched`)
  and aren't sent for reading; a tile that changed after `at_ms` keeps
  waiting for the next report. The engine sends it right after the
  regions that cover what the extension found, and only under the guards in
  [browser-extension.md](browser-extension.md#what-the-engine-does-with-it).

Pending areas from the selected snapshots are intersected with unverified
tiles; merged tile runs are clipped to the pending area and covered as
`Unverified`. Content that appears and disappears between two OCR passes
(a flash, text scrolling past) is never checked, so inside a pending area it
stays covered; it is never shown just because a later frame was checked. A
tile that changes every frame (video, non-rigid animation) is covered inside
pending areas until it settles. Outside pending areas only detected regions
are covered, which is why stricter settings widen the pending areas.

History is pruned to the oldest frame still held, shown, used as the change
reference **or out for analysis** (up to 3 s), so a check that comes back
late still lands in its own epoch and can still follow motion.

**Reveals** (`Pipeline::set_reveals`, module `reveal_watch`). The engine
hands over what the user revealed (click to reveal) before the snapshot that
lifts its covers: per thing an id, its desktop rect, its category and
`since`, the frame its pixels were read at. Each time tiles change (every
diff applied: as frames arrive, before an analysis readback, before a
compose) and when the list arrives, every watch is looked at as of the newest
frame whose changes are known: it trips when a tile under it changed after
`since` and isn't checked as of that frame (`TemporalModel::new_content_in`;
content only moved there intact keeps its check), or when tile history
doesn't reach back to `since` (capture restarted, history forgotten). A
tripped watch is covered (its category, its rect) in every frame composed
from then on, stays tripped while the engine keeps sending it, and is
reported once (`PipelineEvent::RevealsChanged`); `Pipeline::changed_reveals`
lists the tripped ids. This doesn't wait for sensing: an analysis frame held
back while OCR is busy can't delay it. The pointer alone passing over a
revealed thing isn't a change (see `pointer`). The list is kept in `Shared`
so a restarted compose thread watches it too (its first frame trips
everything).

## Motion

Pure logic in `motion` (unit-tested against a CPU reference of the shader);
the GPU part is two extra outputs of the tile diff shader.

- **Signatures.** For every tile, the shader hashes each of its 64 pixel rows
  (a *row signature*, per tile column) and 64 pixel columns (a *column
  signature*, per tile row): murmur3-mixed sums of `rgb ^ position`, bit 0 set
  when the segment is one flat colour. They are read back with the change
  counts (516 bytes per tile, ~260 KB at 1080p, ~1 MB at 4K) through the same
  staging pool. `Sigs::from_image` is the bit-exact CPU reference.
- **Estimation** (`motion::estimate`, capture thread, every resolved diff of a
  1:1 capture whose place didn't change). Vertical: within each tile column,
  rows of the new frame are looked up in the old frame within ±512 px;
  samples from changed tiles vote with sequences of 6 rows that occur exactly
  once nearby. The winning shift needs ≥ 6 votes and twice the runner-up.
  Then every position is checked: moved if it equals the old signature at
  the shifted place and isn't simply static (flat colour may be both). Runs
  of moved rows are accepted only if one of their 6-row sequences is unique
  near its source (repeated content proves nothing), and the whole estimate
  needs ≥ 24 moved rows with content. Horizontal is the same on columns; the
  better-supported axis wins. Rows under the mouse cursor (from
  `GetCursorInfo`, which WGC draws into frames) are bridged inside a run but
  never count as proof, and their tiles are never exact copies. Result: a
  `Move { dx, dy, dst, exact, bridged, same, kept, changed }`: the moved
  area `dst` (content there equals the old frame's content at
  `dst - (dx, dy)`), the changed tiles fully inside it (`exact`), the tiles
  where the pointer was bridged, and the changed area. `same` and `kept`
  say what did *not* move, position by position: `same` is every pixel row
  (per tile column) that is what it was in the previous frame at the same
  place, on the columns that changed; `Kept` knows it for every line of the
  frame, and which of those positions aren't one flat colour. Such pixels
  show what they showed, whatever a move says.
- **Temporal model.** Steps are recorded per frame (`record_motion`, after
  `record_changes`); a frame whose previous frame wasn't examined breaks the
  chain. `covers(F)` carries each selected snapshot's content-anchored
  regions from its stamp to `F` through the steps in between
  (`track_cover`): inside `dst` they move; outside it they stay unless their
  place provably shows other moved content; where the remainder changed it is
  also covered where the move would have put it, as far as the pixels there
  changed. Flat colour that didn't change fits any move and holds nothing,
  so such parts go where the rest of the cover goes (text that stays put
  beside a scroll keeps one whole cover). A cover never leaves pixels with
  content that are what they were (`Kept`): a line that shows up again one
  line further down is a copy, and the original is still there. And when
  nothing a cover was on is where it was (`Kept::emptied`: every position
  changed or is flat colour), there is no cover to keep whole: only the
  pixels that changed in place and aren't moved content stay covered (they
  are unread, so their tiles are read and the read takes the cover away),
  and the flat parts are let go. Without this, something that disappears
  from over a scrolling page left pieces of its cover on the blank page
  until the next refresh. A cover that splits into more than 24 pieces
  becomes their bounding box.
  OCR regions move, UIA/DOM regions cover both places, window and manual
  regions never move; without a complete chain nothing moves. An exact tile
  whose source was verified in the previous frame is verified too, when the
  step is recorded or later when the source's check arrives
  (`mark_verified` replays the steps after it). Steps are kept back to the
  oldest kept snapshot (at most 1024).
- **Analysis.** Checks are carried row by row along a vertical move: a row
  is checked when the move provably brought it from a checked row (never in
  a tile where the pointer was bridged), when its own pixels didn't change
  and it was checked, or when its whole tile didn't change. A tile whose
  rows are all checked is not marked dirty (its covers and checks came with
  the content); everything else that changed is.
- **Engine.** Each resolved step also goes into a `MotionLog` in desktop
  pixels (`MAX_LOG_STEPS`, 1024 steps: about 17 s of continuous scrolling); `Pipeline::motion_span(from, to)` hands out the steps
  after `from` up to `to` with the range the log knows. `latest_frame_id` is
  published only after a frame's diff and motion are resolved, so the log
  always covers every stamp the engine uses.

## Compositor

All passes are one fullscreen triangle into a viewport (exactly the cover
rect), so covers never bleed and layout never moves. Each cover is drawn in
its type's style (`style.byType`, else `style.kind`: `style::CoverStyles`)
by `win::cover::CoverPainter`, reading the captured frame, never another
cover. Covers are drawn weakest style first (`style::in_draw_order`, from
`veil_core::compose::DRAW_ORDER`): every blur, then every pixelate, then
every solid block, each style's covers in their usual order. So where covers
of different styles overlap, the strongest wins: a 64 px unverified tile
(blur) over half a password field shown solid can't put a blur of the
password back on top. Labels go on after all covers. The CPU reference for
all of it is `veil_core::compose`, which draws in the same order from the
captured frame (`gpu_overlapping_covers_show_the_strongest_style` checks
the two agree).

- **Blur (irreversible):** box downsample ×4 (stage 1), box downsample ×2…×8
  (stage 2; total factor 8/12/16/24/32 for strength 1–5), separable Gaussian on
  the tiny image, bilinear upsample over the rect. Sampling is clamped to the
  rect so nothing outside leaks in. Even strength 1 averages 64 pixels into
  one before blurring; the end-to-end test measures a 4 px checkerboard going
  to zero variance.
- **Pixelate (unreadable):** `veil_core::compose::pixel` step for step, in
  three passes. `ps_pix_avg` writes one texel per block into a 256×128 grid
  texture: the block's average from integer sums. A cover under 128 px tall
  (×source height / 1080) is one row of blocks as tall as the line; taller
  ones get rows of 64 px or more; blocks are at least as wide as tall and
  16–32 px by strength, and split the cover evenly. `ps_pix_mean` writes
  the mean of the block averages into one texel. `ps_pix_out` draws the
  cover: each pixel finds its block, mixes it [1 2 1] with its neighbours,
  shows the mean if the result is within 40 levels of it on every channel
  (a line of text always is), snaps to 16 levels after a dither and adds a
  per-block texture of ±12 levels. Both come from a 64-bit key
  (`veil_core::compose::new_key`), new for every capture the pipeline
  starts, never logged or sent anywhere. Its halves are independent: the
  low half and the cover's size key the texture (content-free, and a moving
  cover keeps its pattern), the high half alone sets the dither, passed to
  the shader as a number. The dither is the same for every cover while the
  key lasts: one that changed with the cover's size, which jitters from
  frame to frame, could be averaged over frames to read the mean far
  finer than 16 levels. Limits: the texture's half is visible in the
  output and could be found by search, which only gives back the texture;
  within one capture a viewer who sees many covers over colours they know
  can narrow the dither down, which still leaves the mean to 16 levels.
  Why this can't be read back, and what it still shows: the top of
  `crates/veil-core/src/compose/pixel.rs`. The GPU output equals the CPU
  reference pixel for pixel (`gpu_pixelate_matches_the_cpu_reference`).
- **Solid:** `style.color`, or the theme's block colour with
  `style.matchTheme`.
- **Label:** "Hidden by Veil · <type>" (`veil_core::compose::label_text`) in a
  rounded pill, Segoe UI Variable Text (Segoe UI fallback), semibold,
  size scaled to the source height (13 px at 1080p). Falls back to "Hidden by
  Veil" if the typed text doesn't fit, skipped if the pill doesn't fit or
  would overlap a bigger cover's pill. Text layout is the expensive part, so
  labels are drawn into a transparent layer of their own only when the
  labelled covers, the frame size, the label setting or the colours change
  (`LabelCache`), and each frame copies just the pills from that layer onto
  the composed frame (`Gfx::draw_over`, `ps_layer`). A cover that moves
  draws its labels again. Colours from
  `veil_core::compose::palette`: a dark pill with light text, or, with
  `style.matchTheme` and a light theme, a white pill with dark text. The Spotlight curtain (category
  `spotlight`) gets no label (`style::has_stream_label`) and the highlight
  overlay doesn't outline it (`style::has_highlight`); it's drawn in the
  user's hide style like any cover.
- **Theme:** `PipelineOptions.scheme` is the light or dark theme the engine
  resolved (Discord's during a protected Go Live, else the app's or
  Windows'; [engine.md](engine.md#hide-style-theme)). It only matters with
  `style.matchTheme`; a change recomposes the frame on screen at once, like
  any style change.

## Coordinates

Everything entering or leaving the crate is desktop physical pixels.
Source-local = desktop − source origin (monitor rect, or the window's DWM
extended frame bounds, refreshed every frame for window shares), scaled if the
captured content size differs. Each frame records its mapping, so held-back
frames, analysis frames and late `mark_verified` calls use the mapping from
*their* capture time. Every pipeline thread sets per-monitor-DPI-aware v2 on
itself, so it works even if the host process isn't.

## Analysis frames

Changed tiles accumulate in a bitset. When the analysis channel isn't full and
nothing is in flight, pending diffs are resolved, the dirty tiles are merged
into rects and a batch is taken: rects in reading order while their bounding
box stays ≤ 4 MP (a single huge change is split into tile-row bands). The
area read back is that bounding box plus context (256 px left and right, 32 px
above and below, clipped to the frame, only while it stays under the cap), so
OCR sees whole words and lines around a small change; only the dirty rects are
reported as `dirty`. The area of the newest frame is copied to a staging
texture and mapped on a later iteration. `AnalysisFrame.area`/`dirty` are
desktop rects; `image` is BGRA of `area`; `kind` says why it was sent. If
`try_send` fails the tiles go back into the accumulator. Reading the newest
frame (not the frame where the change happened) is deliberate: OCR results
describe current content. Readbacks are paced by OCR, never per frame.

**Reading back only what will be read** (`veil_core::frame::AnalysisGate`,
`Pipeline::set_analysis_gate`). Sensing publishes whether changed content
or any work is queued or being read. While it is busy with changed content
nothing is read back: the changed tiles stay in the accumulator and one
readback of the newest pixels replaces the many that would only have waited
in sensing's queue (a GPU copy, a map and a few megabytes each). Sensing
wakes the compose loop when it runs out of work. Two nets keep a broken gate
from stopping reads: a frame counts as arrived 300 ms after it was sent even
if sensing never acknowledged it, and after 1 s of "busy" the waiting tiles
are sent anyway. Without a gate (tests, the demo) the channel alone paces
readbacks, as before.

**Pointer-only changes** (`pointer`). The pointer is drawn into captured
frames, so moving the mouse changes a tile or two per frame. When a frame's
changed tiles all lie under the pointer's old and new position, the changed
pixels fit twice the pointer's area and the tiles' row/column signatures
changed only inside the pointer's rows and columns, the change is the
pointer and nothing is recorded: no epoch, nothing to read. The tiles go
stale for the refresh instead, which reads them once the pointer has left.
This never applies inside a pending area (there a change must cover) or to
a frame with scrolling.

**Moving pictures** (`sweep`, `performance.motionCheckMs`, default 500).
A tile that changes frame after frame with no scroll to explain it (video,
a game, a spinner, an animated emoji) would be read on every frame, and
nearly every read finds what the last one found. Each change that follows
the previous one within 110 ms heats the tile by one; one unit cools off
every 125 ms. At 8 the tile is *animated* and stays so through pauses of a
few seconds (it then cools every 400 ms); changes that come slowly (typing
where a video just was) take 2 units each, so it is an ordinary tile again
after a few keys. Typing, scrolling and one-off changes never heat up.

While an animated tile keeps moving it is sent once per interval. Intervals
start at multiples of `motionCheckMs` on the engine clock, the same for
every tile, so everything that moves is read back together in one batch.
The moment the tile holds still it goes out at once: "still" is three of
its own frame times without a change, between 50 ms (a 60 fps video) and
150 ms. So the frame a video pauses on, the end of an animation and a menu
that opens over a game are read without waiting for the interval.

The same holds for part of a tile (**fresh still detail**, `still`). The
diff shader keeps, for every pixel, how many comparisons in a row it has
stayed within 1 (of 255) per channel of the frame before: rounding,
nothing more, so the slow parts of a picture next to text don't pass as
still (half a byte a pixel on the GPU, 1 MB at 1080p). Per tile it counts
the pixels that reach four in this comparison, exactly then, and sit on an
edge: a luma step of at least 48 to the pixel right of them, and apart
from those, to the pixel below them. A tile with at least 16 of each has
something new at rest on it (a line of chat, a subtitle, a killfeed entry,
a lobby code, a notification over a game). Text strokes and the outlines
of things drawn over the picture have edges both ways; flat areas,
gradients and noise have none, and a flat shape sliding over the picture
(whose inside holds still while it covers it) only along the side it
slides along. Anti-aliased edges and see-through panels move less than the
picture behind them, so where it moves slowly a few of their pixels pass
as still now and then; 16 keeps those out (4 let through 35 times as many
in the perf benchmark's video). If the tile is animated and has a change
waiting, it goes out with the next batch instead of at the interval, and
twice more 250 ms apart while the detail stays, since one read of text
over a moving picture can fail where the picture behind it is as light as
the text (`Sweep::fresh_detail`); then it follows the interval again.
Detail that comes to rest within 250 ms of the last time isn't new
(something that flickers). The tiles around it go with it, since a line of
text runs on past the tile it came to rest in, to the side or across a
tile row, and OCR's context stops at a held tile. Each pixel counts once
per stay, so text that stays costs nothing after that, and a line replaced
in place comes to rest again and is read again. Text that moves with the
picture (a sign in a game world, a name over a moving player, credits
rolling) is read at the next interval boundary: at most the interval plus
one read later (about 0.65 s by default). `motionCheckMs = 0` reads every
change, as before.

Pacing never applies where content is covered until checked: tiles inside
a pending area (`TemporalModel::pending_tiles`) are always sent at once, so
popups, new windows, terminals and everything under Paranoid uncover as
fast as OCR allows. Animated tiles are left out of refresh bands (they are
read on their own schedule).

**Games and videos** (`pace`, `Pipeline::set_paced_areas`; config
`game.mode` and `game.skipMovingPictures`, both off by default). The engine
hands the pipeline areas (desktop pixels) whose moving pictures are read at
a pace of their own (`veil_core::games::paced_areas`): the focused game's
visible part, read every 2 s (`GAME_CHECK_MS`) in game mode, or not while
it moves with skip on; and, with skip on, the visible part of every
ordinary window that may show video (not terminals, editors, password
managers, authenticators, popups or toasts). A window's visible part never
includes anything above it. An area applies to a changed tile only when
all of these hold, checked every time the tile could be sent:

- it lies wholly inside the area (mapped inwards);
- it isn't in a pending area (those are always sent at once);
- it isn't under a cover of the frame last composed: a picture with
  something hidden on it is read as usual, so a detection that is still
  there stays covered and one that has gone takes its cover with it;
- no read is owed to something new that came to rest on it (fresh still
  detail, above): text drawn straight onto the picture goes out with the
  next batch about four frames after it appears, twice more while it
  stays, and then the tile is held again;
- it is a *picture* by its pixels (`Sweep::is_picture`): animated (above)
  and dense, at least 90% of the tile's pixels changed in its last
  unexplained change and on average over the recent ones (the diff
  shader's changed-pixel count). A line of text on a background, a popup,
  a notification, a chat box or an overlay that sits still in the tile
  keeps those pixels the same, so the tile stops counting at its first
  still frame;
- for videos (skip, outside a focused game): it is part of a block of such
  tiles at least 3 by 2 tiles that fills three quarters of its bounding box
  (`pace::video_blocks`), the shape of a player.

Such a tile goes out at the game interval (game mode) or the moment it
holds still (skip, the same "still" as above); every other tile follows the
moving-pictures rule. While a tile is held by its pace its changes count as
deferred (`Sweep::defer`): when it stops qualifying it goes out with the
other moving pictures at the next interval, not on its own, so a box
drifting across a skipped picture doesn't become a read per tile. The
tiles held at a frame go to sensing with the batch as rects
(`AnalysisFrame::paced`, `pace::held_rects`, at most 64 of them): OCR
reads a line of context around every changed rect, and that context now
stops at a held picture, so the tiles along a video's edges or around a
game's HUD don't take the whole picture with them. Nothing
is paced under Paranoid (the engine sends no areas, and everything is
pending anyway), while sensing is stalled or after a crash, and areas don't
survive a compose-thread restart (until the engine sends new ones,
everything is read as usual).

**Browser pages** (`Pace::Extension(BROWSER_CHECK_MS)`, 2 s). The engine
also sends the text area of every page the browser extension reports
`complete` ([browser-extension.md](browser-extension.md)). There any changed
tile, picture or not, waits up to 2 s for the extension to vouch for it
(`Sweep::awaits_vouch`); a vouch takes it off the list unread, and when the
2 s pass OCR reads it as usual (the safety net). It never applies to tiles
in a pending area, under a cover of the last composed frame, or under
Paranoid, and where it overlaps another pace the other one wins
(`pace::more_reading`), since that one holds only moving pictures.

What this can miss, and why both are off by default: text that moves with
the picture (a sign in a game world, a name over a moving player, a page
scrolling inside a video, a note held up in a video call) is part of the
picture. In game mode it is covered up to about 2.15 s after it appears
instead of 0.65 s; with skip on it isn't read while the picture keeps
moving. Text that holds still on the picture is read about four frames
after it appears either way (fresh still detail), unless it never holds
still for four frames (text that pulses or shimmers, subtitles in a video
whose noise shifts them on every frame), or its strokes have too little
contrast to count as detail.

**Settle re-read** (`sweep`, kind `Recheck`). Every 40 ms the tiles that are
unverified at the newest frame, have been quiet for 150 ms, aren't queued and
have no request in flight (twice the measured OCR round trip, 300 ms to
2.5 s) are put back into the accumulator. Each repeat for unchanged content
waits twice as long, up to 8 s, so a region OCR keeps failing on doesn't
spin; a new change starts over. This is what makes the newest content of a
burst (a scroll that just stopped) end up checked even when a read failed,
an analysis frame was dropped (sensing restarting, a full OCR queue) or a
check landed in an older epoch.

**Refresh** (kind `Refresh`). Verified content is read again, one band of
whole tile rows (about 0.6 MP, plus a tile row of context above and below) at
a time, so stale or missed detections are fixed without anything changing.
Only where it can matter: a tile goes *stale* when it changes or the pointer
passes over it, and a band is read once its stale tiles have been quiet for
1 s. A band that never goes quiet is read after 10 s anyway, and every 30 s
(and whenever the config changes, `Pipeline::recheck_all`) every tile goes
stale once as a safety net. A band goes out only when nothing else waits to
be sent, only one is outstanding at a time, and the gap after a band is 5
times its measured round trip (at least 100 ms), so OCR cost, the number of
OCR workers and queueing behind changed content all slow it down. Bands keep
the same geometry, so a band whose pixels are what they were at its last
read costs sensing a hash instead of a recognition (see
[sensing.md](sensing.md#ocr)). Sensing reads refresh frames last and yields
between region groups when changed content arrives.

**Read again** (`Pipeline::read_again`, kind `Recheck`). Sensing can ask
for a desktop area to be read again, whole, from a newer frame: it saw part
of a QR code there (a finder pattern near the edge of what a frame carried,
a strip a scroll revealed or a refresh band that cut a code), and the rest
of the code may be on screen but wasn't in the pixels it had (see
[sensing.md](sensing.md#qr-codes)). The area is mapped to source pixels with
the newest mapping and queued (`analysis::ReadAgain`: at most 8, an area
inside a waiting one adds nothing). Queued areas go out after changed
content and before refresh bands, one per readback, the area itself as the
dirty rect with the usual context around it, whether its tiles are checked
or not (the point is one whole look). An area bigger than a readback is read
in bands; a send that fails puts the area back first. The read vouches for
the area at the frame it was read from, like any other.

## Output, preview and overlays

- **Output** ("Veil — Protected Stream"): `WS_POPUP`, tool window +
  `WS_EX_NOACTIVATE` (Discord sessions) or `WS_EX_APPWINDOW` with the app
  icon and a taskbar tab (`set_output_shareable(true)`). Sized to the source,
  placed just right of the virtual desktop (left of it if that would pass
  ±32000), bottom of the z-order. It refuses moves, hides, minimize/maximize
  and close (`WM_WINDOWPOSCHANGING`, `WM_SYSCOMMAND`), ignores
  `WM_DPICHANGED`, and re-places itself on `WM_DISPLAYCHANGE`. Content lives in
  a child "surface" window with the compose thread's flip-model swapchain. A
  second child carries the black-out swapchain.
- **Preview** ("Veil — Viewer preview"): topmost tool window, resizable,
  draggable by its content, `WDA_EXCLUDEFROMCAPTURE` set before it is ever
  shown; closing it just hides it. If exclusion fails it is never shown.
  `Pipeline::preview_hit` says where a desktop point lands on it
  (`coords::preview_hit`): `Outside` (not on the preview window, or it's
  hidden), `Shows` with the desktop point its picture shows there
  (`coords::preview_to_desktop`: the same letterbox as the drawing, the
  centre of the preview pixel), or `Blank` (on the window but over nothing
  it shows: the bars, its frame, nothing captured, or its bounds can't be
  read). The engine takes picks made on the preview (click to reveal, hide,
  spotlight) as picks on what it shows, and cancels `Blank` ones: the
  desktop behind the preview isn't what the user saw there.
- **Highlight overlay** (F7): one window per monitor, created by the UI
  thread with `WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED | WS_EX_TRANSPARENT`
  (click-through), topmost, no-activate, `WDA_EXCLUDEFROMCAPTURE` (destroyed,
  never shown, if that fails). The compose thread draws them
  (`win::overlay::OverlayRenderer`) with DirectComposition on its own D3D11/
  Direct2D device: each window's visual shows a virtual surface; a redraw
  updates only the areas around old and new highlights (one update per
  cluster of them, with room for what the look draws outside a box:
  `OverlayLook::reach_px`, 96 px, or 224 px with labels), clears them and
  paints the highlights with the `HighlightPainter`
  (`draw_highlights_sized`). Surface memory outside what is drawn is trimmed
  once nothing is left and otherwise at most once a second, not every frame.
  Redraws happen whenever highlights change (new frames, snapshots, checks),
  at most every 4 ms, every display frame (DWM's refresh period) while
  content moves, and ~60 fps while an entrance animation runs. The look
  comes from `UiDesired.overlay*` (`overlay_rev` is also bumped when
  Windows' animation setting changes); the UI thread only shows and hides
  the windows.
- **What the overlay shows** is not the stream's covers but
  `TemporalModel::marks` for the newest frame whose motion is known: one
  plain box per hidden thing. Covers over-cover on purpose (a live UIA/DOM
  report is covered both where it was reported and where its content went,
  tracked covers split into pieces at a moving area's edge, unchecked areas
  are tile steps); drawn on a moving screen that reads as trails, stacked
  boxes and blocky steps. Marks move each region rigidly with the content
  under most of it (and drop it once its content scrolled out of its pane),
  show the same thing reported twice once (newest first), and show
  unchecked areas as a few plain boxes (tiles within a tile of each other
  joined). While content moves, marks are carried ahead at its recent speed
  (moves of the last 90 ms, from frame capture times) to when the drawing
  reaches the screen: half a refresh after now, never more than one capture
  gap past the newest captured frame, and the newest frame's own time once
  no frame has come for 1.5 capture gaps (the source stopped). Speed
  guesses end when a frame 1.5 move intervals (≤ 45 ms) after the last move
  didn't move, and are never made more than 70 ms past a frame. Marks never
  decide what a stream shows. The entrance animation keeps a box's age when
  it moves, including a fast scroll that jumps it past its old place (same
  size, same column or row, ≤ 480 px).
- **Highlights stay off Veil's windows** (`overlay_clip`). Viewers never
  see Veil's own windows (the app, the preview, heads-up notes; all
  excluded from capture), so nothing on them is hidden, and a box drawn
  over one only gets in the user's way. Wherever a Veil window is what the
  user sees it sits above whatever a box marks (the marked thing is in the
  capture, the Veil window isn't), so the overlay leaves those pixels
  transparent: each update paints the highlights as usual, then clears the
  Veil areas inside it (`highlight_paint::clear_areas`, aliased axis-aligned
  clips, whole pixels). Boxes are clipped, not dropped: the rest still
  shows. "Where a Veil window is what the user sees" = each Veil window
  minus the ordinary windows above it (a browser over Veil's app keeps its
  boxes there). Sensing reports that stack in z-order
  (`Pipeline::set_veil_windows`, from `SenseUpdate::VeilWindows` through the
  engine; the overlay and pick windows are see-through and never in it);
  capture adds its own preview and note windows on top when sensing hasn't
  listed them yet. Positions are not taken from that report: before overlay
  redraws the compose thread asks Windows where those few windows are right
  now (`overlay::visible_bounds`: visible, not minimized or cloaked, DWM
  bounds; about 5 µs a window). It asks every 16 ms while highlights are
  drawn and a Veil window is about, on every redraw while they move (and
  for 300 ms after, redrawing every display frame), and at once when the UI
  thread moves, shows or hides the preview or a note. Following a dragged
  window the clip lands within a frame or two (median 5 ms, max ~10 ms in
  `overlay_keeps_off_veil_windows_and_notes_stay_out_of_the_way`). Desktop
  physical pixels throughout: each monitor's surface only shifts the areas
  into its own pixels, so a monitor's DPI scale never moves them. The stream
  is untouched: it covers everything underneath exactly as before.
- **Heads-up note** ("Veil heads-up", `win::heads_up`): one window, made with
  the others and reused, `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST |
  WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`, `WDA_EXCLUDEFROMCAPTURE` before it is
  ever shown (destroyed and never used if that fails), `MA_NOACTIVATE` and
  `HTTRANSPARENT`, so it never takes focus or a click.
  `Pipeline::show_heads_up` (the engine decides when:
  [engine.md](engine.md#heads-up-notes)) hands the UI thread a `HeadsUp`: two
  lines of fixed copy (`&'static str`, so a note can't carry screen content)
  and the rect it's about. The card goes centred near the bottom of that
  monitor's work area (clear of Windows' notifications in the corner),
  sized by its text and the monitor's scale: a dark rounded card with a
  soft shadow, a shield badge in Veil's accent colour, a semibold title and
  a quieter second line (Segoe UI Variable), painted once per note with
  Direct2D into a small bitmap. It fades in over 160 ms rising 8 px, stays
  4.5 s and fades out over 260 ms (instant under reduce motion); fades only
  change the layered window's alpha and position (a 16 ms timer while
  fading). A note while one is up replaces its text and restarts the hold.
  Notes are held back while an exclusive full-screen Direct3D app or
  presentation mode runs (`SHQueryUserNotificationState`); not for "busy",
  which Windows also says for any window covering a whole monitor (Discord
  maximized on a monitor without a taskbar). The engine also holds them
  while a game is in front and the highlights pause for it (any window
  mode, see engine.md).
- **Pick mode**: separate layered windows (one per monitor, `UpdateLayeredWindow`)
  drop `WS_EX_TRANSPARENT`, get a faint dim (also makes every pixel
  hit-testable) and a crosshair. Press/release under 6 px → `Point`,
  otherwise `Rect` (dashed selection drawn live). Esc (low-level keyboard
  hook, swallowed), right-click or 60 s → `Cancelled`. Highlights stay
  visible underneath. Every `begin_pick` gets exactly one `Pick` answer, in
  order: a new request first cancels the pick on screen, and requests
  replaced before the UI thread saw them are answered `Cancelled` too, so
  the engine can tell which pick an answer is for.

## Highlight overlay styling

The overlay is the user's own view; nothing here touches the stream or the
compositor. `PipelineOptions.overlay` (`viewer.overlay`) and
`PipelineOptions.reduce_motion` (`app.reduceMotion`, `None` = Windows'
"Animation effects") reach the UI thread through `set_options`, so changes
apply live. Whether the overlay is on at all is the engine's call
(`show_highlights`; see engine.md).

Two layers, so any renderer can draw the same thing:

- `highlight_style` (pure, unit-tested): `OverlayLook::resolve(config,
  reduce_motion)`; `build_ops(look, items, bounds, scale, now, out)` turns the
  highlights on one surface into `PaintOp`s (fill, stroke, line, dot, clip,
  tag, badge) in surface pixels, sorted "checking" first and big before small,
  labels last, and returns when the last entrance animation ends.
  `AppearTracker` remembers when each highlight first appeared (same category
  and overlapping within 8 px = the same thing, moved), so scrolling content
  doesn't re-animate.
- `win::highlight_paint::HighlightPainter` executes the ops on any
  `ID2D1RenderTarget` (an `ID2D1DeviceContext` is one):

  ```rust
  painter.set_look(OverlayLook::resolve(&cfg, reduce_motion)); // returns true if it changed
  // between BeginDraw and EndDraw; units = physical pixels (96 dpi target)
  let until: Option<u64> = painter.draw_highlights(rt, &highlights, (origin_x, origin_y), monitor_scale, now_ms);
  // Some(t): an entrance animation runs until engine-clock time t, keep redrawing
  ```

  Pass every highlight (not just the surface's) so animation tracking happens
  once. It caches one solid brush per render target (recoloured per op),
  stroke styles per factory and DirectWrite formats/layouts, so a normal frame
  creates no Direct2D resources. Labels use Segoe UI Variable (semibold),
  icons Segoe Fluent Icons or Segoe MDL2 Assets, grayscale text AA.

Sizes are px at 100% and multiplied by the monitor's scale
(`GetDpiForMonitor`, updated on `WM_DPICHANGED`); stroke widths round to whole
pixels so lines stay crisp. Designs (`style`):

| Style | Draws |
|---|---|
| `outline` | rounded outline just outside the thing, whisper of fill, faint dark keyline so light colours read on white |
| `corners` | the outline clipped to four corner brackets (arm 28% of the short side, 6–24 px) |
| `underline` | a round-capped bar below the thing; never paints over it |
| `tint` | a 30% wash, no line |
| `glow` | six soft halo rings, a line and a light core |
| `stripes` | 45° stripes clipped to the area, inside an outline (corners ≤ 4 px) |
| `blocks` | solid fill at the chosen opacity, like viewers get; tags are the stream label's dark pill |
| `dots` | a ringed pin on the top-left corner and a faint wash |

"Checking" (`Unverified`) areas follow `unverified`: `dashed` (every line
dashed 3:2.5 × width, round caps; styles without lines get a dashed outline),
`dimmer` (half alpha), `same`, `hidden`. `colorMode = by_group` colours by
category group (Okabe–Ito where it can be: secrets/coding vermilion, personal
sky blue, money green, notifications yellow, Discord purple, browser blue,
apps and manual violet, gaming rose, checking amber). With `colorBlindSafe` on,
`by_group` keeps to Okabe–Ito plus a light grey (`SAFE_GROUP_COLORS`: apps and
manual share the browser's blue, gaming is light grey), chosen so any two
colours stay at least ΔE 15 apart as seen with protanopia, deuteranopia and
tritanopia (Machado 2009 simulation, checked by a unit test), and every
highlight gets a **mark**: a 15 px chip (at 100%) just outside its top-right
corner (the right end of an underline) in the highlight's colour, with a dark
ring and a shape in contrasting ink, one per kind (`mark_for`): logins and
secrets an asterisk, personal a dot, money a diamond, notifications a
triangle, Discord a square, browser a ring, coding two bars, apps and manual
a cross, gaming a plus, checking three dots. Marks are drawn after the shapes
and before labels, with existing paint ops only (dots, lines, a fill, a
stroke), and a tag beside a line of text moves right to clear them. In
`single` mode the marks come in the user's colour. Tags show `Category::label()` only (never matched
text): beside a line of text when there's room, else above the area's
top-left corner, inside it at the top of the screen, centred on blocks; a tag
that would overlap an earlier one is skipped. Animation: `fade` (220 ms
ease-out), `pulse` (fade plus one ring growing 16 px over 900 ms); under
reduce motion pulse becomes a fade. The app's preview mirrors all of this in
`app/src/lib/overlayStyle.ts`.

## Fail-safe

- The output can only show `safe` (fully composed), a card, or black. Raw
  slots are never bound to a swapchain.
- **Watchdog**: the compose loop beats every iteration (≥ every 50 ms). If it
  is silent for > 1 s (`STALL_BLACK_MS`) and `failClosed` is on, the UI thread
  shows the black-out child (an opaque black swapchain from its own D3D device)
  and hides the stream surface, and `FailSafe { engaged: true }` is emitted.
  With `failClosed` off the last composited frame stays and one `Error` is
  emitted. Release needs a fresh heartbeat *and* a present after the black
  went up.
- **Crash**: a panic or device error ends the compose thread (caught with
  `catch_unwind`, payload never logged). The watchdog blacks out regardless
  of `failClosed`, then restarts the thread, which recreates the device,
  swapchains and the capture the user asked for; the output stays black until
  the new thread presents.
- **UI thread**: every window procedure runs under `catch_unwind`; a panic
  marks the UI poisoned, the compose thread switches to black and the watchdog
  engages.
- **Sources**: `SourceLost` when the window closes, is minimized/hidden or
  the monitor disappears (closed window/monitor also stops the capture);
  `SourceMoved` on a move/resize or when a minimized window comes back.

## Off-screen capture findings

`spike_tests::offscreen_window_capture_spike` (manual, `--ignored`) places
windows entirely outside the virtual desktop and captures them with WGC
(Windows 11 24H2, two monitors, NVIDIA):

| Case | Result |
|---|---|
| GDI-painted window (class brush) off-screen | **not captured**: frames are transparent black (`[0,0,0,0]`) |
| Flip-model swapchain directly on an off-screen tool window | captured, correct pixels, and new presents arrive (green → blue) |
| Swapchain on a child of an off-screen parent (Veil's layout) | captured correctly |
| GDI black child shown over that swapchain | still captured as the swapchain's content (GDI isn't composed off-screen) |
| Swapchain child hidden | captured as transparent black |
| Swapchain on an off-screen `WS_EX_APPWINDOW` window (shareable mode) | captured correctly |

Consequences, all implemented:

- Fully off-screen placement works, so the output never needs to be on any
  monitor (no z-order or edge-of-monitor compromise).
- Everything visible in the output must come from a swapchain. That's why the
  watchdog's black-out is a swapchain child with its own device, plus hiding
  the stream surface as a second layer (captures as black, alpha 0).
- `end_to_end_compose_of_synthetic_window` then runs the real pipeline on a
  synthetic off-screen source and captures the off-screen output: exact
  solid covers, blur, labels, pending/verified, panic, pause and the
  black-out (opaque, alpha 255) all verified by pixel.

Unverified: whether Zoom/Teams/Meet window pickers list an off-screen
`WS_EX_APPWINDOW` window (OBS lists any visible non-tool top-level window).
If one doesn't, the fallback is a 1-px sliver on a non-shared monitor edge;
not implemented.

## Perf notes

- The performance meter's frame times (`PipelineStats::capture_us`,
  `compose_us`): capture time is the capture thread's CPU-side work on one
  frame (copy into the ring, change map dispatch, analysis hand-off);
  compose time is composing and presenting one output frame. Both are
  wall-clock time on the thread that issues the GPU work, not GPU time, and
  are kept as p50/p95 over the last 128 frames.
- No per-frame CPU copies of pixels: per frame there is one GPU copy into the
  ring, one compute dispatch (reads two frames once), a 4 B/tile readback,
  and at present time one full-frame copy pass, the cover passes (work
  proportional to cover area / 16), a GPU copy into `safe` and one draw per
  swapchain.
- Ring: up to 768 MB of slots (24 at 4K, 52 at 1440p, capped at 64), created
  lazily. 4K at 144 Hz with 100 ms holdback needs ~18 slots. Longer holdbacks
  at 4K/144 Hz drop incoming frames when the ring is full (output fps drops,
  protection doesn't); the adaptive delay never grows past what the ring
  holds.
- Analysis readback is ≤ 4 MP per send, and happens only when sensing will
  read it right away (the analysis gate).
- Measured with `veil-engine`'s `perf` benchmark (release build, 1080p at
  60 Hz, 12 logical processors, Balanced; engine process only, share of one
  core; 8 s per workload, so a few points either way between runs).
  "Before" is the build without the gate, the OCR caches, pacing, pointer
  handling, stale-only refresh, the frame cap, pixel-true motion and
  piece-by-piece reading. Sharing one window:

  | On screen | Before | Now |
  |---|---|---|
  | nothing changing | 5.5% | 0.8% |
  | a blinking text caret | 14.5% | 1.4% |
  | a small spinner | 58.4% | 10.7% |
  | full-window video at 60 fps | 144.9% | 25.2% |
  | typing | 16.6% | 3.3% |
  | continuous scrolling | 184.0% | 37.5% |

  A new fake address was hidden 25–67 ms after it appeared (43–340 ms
  before) in every row except video, where reading is paced: 109–370 ms
  (119–136 ms before; `motionCheckMs = 0` reads every change again, at
  about the old cost). Its cover was gone 40–101 ms after it left (about
  250 ms in video).

  Sharing the whole screen, with the same window on a desktop that had
  other things moving on it (so the numbers say more about the desktop
  than the table above does): 161–270% before, about 25–75% now for
  everything except scrolling, and about 60% for a scrolling window that
  doesn't fill the screen (88% on main, measured on the same desktop just
  before; 160–183% on a busier one earlier). That last case costs more
  than sharing the window alone: the tiles a window's side edges run through hold the
  neighbour's static pixels next to the window's moving ones, so they are
  read again with their context on every round (lines known from before
  cost a hash).
- Games and videos, same benchmark and machine (`VEIL_PERF_ONLY=video,game`,
  sharing the stage window). The video is a 1100×470 moving picture inside
  the page, the game a moving picture over the whole 1500×826 window with a
  HUD and a chat box on panels; both have four solid boxes drifting over
  them, which hold still inside their tiles the way text would ("no boxes"
  is `VEIL_PERF_PLAIN=1`). Engine CPU (share of one core) and OCR engine
  time per second:

  | Workload | Defaults (both off) | Every 2 s (game mode's pace) | Skip on |
  |---|---|---|---|
  | video, main | 22.9%, 65 ms | 17.0%, 38 ms | 18.9%, 47 ms |
  | video | 25.2%, 74 ms | 18.6%, 39 ms | 16.8%, 46 ms |
  | video, no boxes | 20.7%, 62 ms | | 20.1%, 42 ms |
  | game, main | 29.3%, 190 ms | 21.9%, 63 ms | 19.1%, 58 ms |
  | game | 27.9%, 128 ms | 21.3%, 56 ms | 20.5%, 61 ms |
  | game, no boxes | 30.5%, 146 ms | | 23.4%, 54 ms |

  "Main" is the build before fresh still detail. Game mode needs a focused
  game and the stage never takes the focus, so the "every 2 s" column sets
  `motionCheckMs` to 2000 for every moving picture instead. The fake
  address is drawn straight onto the moving picture with no background of
  its own, so its tiles still count as picture: the case pacing gives up.
  It was hidden after:

  | Workload | Defaults (both off) | Every 2 s (game mode's pace) | Skip on |
  |---|---|---|---|
  | video, main | 67–373 ms | 0.3–1.1 s | 370 ms once, not within 6 s twice |
  | video | 109–370 ms | 83–135 ms | 108–127 ms |
  | game, main | 100–572 ms | 1.0–3.0 s | not within 6 s (3 of 3) |
  | game | 84–118 ms | 108–127 ms | 101–109 ms |

  and its cover went 20–265 ms after it left (about 2 s on main at game
  mode's pace). Fresh still detail marked 1.5–4.8 tiles a second (its
  neighbours included) on these pictures and costs no more CPU than the
  run-to-run noise. The CPU left over is mostly capture and compositing at
  60 fps, which none of this changes; with skip on, what is read is the
  tiles along the pictures' edges and boxes, and whatever comes to rest
  on them.
- The compose loop sleeps on a high-resolution waitable timer, so frames go
  out within ~1 ms of their due time.
- The highlight overlay redraws only the areas around old and new highlights
  on the GPU (DirectComposition virtual surface). Measured (debug build,
  1080p, 20 moving highlights): ~1 ms of CPU per redraw, against ~4 ms for
  the previous monitor-sized `UpdateLayeredWindow` (which also ran at most at
  20 Hz and scales with monitor area).
- Motion estimation: a few hundred hashed lookups plus one linear pass over
  the changed tiles' signatures per frame on the capture thread.
- Shader compilation (D3DCompile) happens once per compose-thread start.

## Testing

- `cargo test -p veil-capture`: unit tests for all pure modules.
- `cargo test -p veil-capture -- --ignored --nocapture --test-threads=1`:
  Windows integration tests (need a GPU or WARP):
  - `offscreen_window_capture_spike`: the table above.
  - `gpu_pixelate_matches_the_cpu_reference`: lines of real text (fake
    strings, DirectWrite), a window-sized cover and one sticking out of the
    frame, pixelated on the GPU and by `veil_core::compose`: every pixel
    equal, nothing outside a cover touched, and every block of a text line
    well inside the dead zone (prints how far).
  - `gpu_pixelate_shows_two_strings_under_one_box_the_same`: the same
    digits in a different order under the same box give identical output.
  - `gpu_styles_per_type_and_theme_labels`: blur, solid and pixelate side by
    side by type, with labels in the dark and the light theme.
    `VEIL_STYLE_SHOTS=<dir>` writes BMPs of every step of these three (look,
    never commit).
  - `end_to_end_compose_of_synthetic_window`: standby before regions, solid,
    blur and pixelate covers (exact rect edges, pattern destroyed), labels,
    pending/unverified then verified, a watched reveal that shows until its
    pixels change in place and is then covered with nothing from the engine
    (`RevealsChanged` sent once, `changed_reveals`), panic black, pause card
    and the pause picture, watchdog black-out (opaque), analysis frames,
    `SourceLost`.
  - `watchdog_blacks_out_on_stall_and_crash`: a real 2.5 s compose stall
    (black + `FailSafe` engaged, then released) and a real compose panic
    (black, restart, capture resumed, stream back after fresh regions).
  - `highlight_paint_*`: every overlay style rendered offscreen with the
    real painter, checked by pixel (corners leave edge middles empty,
    underline never paints over the thing, tags beside lines, hidden
    "checking", DPI scaling, fade timing). With `VEIL_OVERLAY_SHOTS=<dir>` it
    also writes a BMP of every preset over a fake screen at 100% and 150%.
  - `highlight_paint_clears_veil_window_areas_to_the_pixel`: a box clipped
    by a Veil window keeps its visible rest and leaves nothing on the
    window, edge exact; only inside the update area.
  - `heads_up_note_paints_a_readable_card_at_any_scale`: the note card at
    100/150/200%: opaque dark card, faint shadow, accent shield, light text
    on both lines. `highlight_paint_pictures_of_veil_windows_and_notes`
    writes `veil-window-before/after.bmp` (boxes over a mock Veil window,
    without and with the clip) and the note on light and dark backgrounds
    when `VEIL_OVERLAY_SHOTS` is set.
  - `pick_mode_outcomes`: click → `Point`, Esc → `Cancelled`, a new request
    cancels the running one. Shows the pick dim on screen for a moment.
  - `gpu_signatures_match_the_cpu_reference`: the shader's row/column
    signatures equal `Sigs::from_image` bit for bit (partial edge tiles) and
    find a 17 px scroll.
  - `gpu_overlay_draws_lets_clicks_through_hides_from_capture_and_is_cheap`:
    the DirectComposition overlay shows on screen, `WindowFromPoint` passes
    through it, screen reads stop seeing it once excluded, and it costs less
    per redraw than the layered-window path (prints both). Screen reads are
    taken over a plain backdrop window, so a busy desktop behind the test
    spot can't change them.
  - `gpu_overlay_stays_off_a_veil_window_and_follows_it`: a stand-in Veil
    window under the real overlay on screen: no outline on it, the rest of
    the box drawn; the window moves and the clip follows (the newly
    uncovered part of the box shows), it hides and the clip goes. Prints
    what asking a window's bounds costs (~5 µs warm).
  - `overlay_keeps_up_with_a_scroll`: a window scrolls a noise page at
    400 and 1500 px/s and stops dead (then draws nothing, like a browser);
    every overlay drawing is compared with where the hidden item really is
    at the time it aims for. Prints mean, max and frame-to-frame jitter of
    the error with and without carrying ahead, and the overshoot after the
    stop; asserts one box per item while it moves, less error than without,
    and boxes back on the content once it stopped. Measured on a 144 Hz
    desktop: 400 px/s ~2 px mean error (7 px without), 1500 px/s ~5 px
    (32 px without), overshoot after a dead stop at 1500 px/s ≤ ~40 px for
    ~20 ms. `VEIL_TRACE_STOP=1` prints every drawing around the stop.
  - `overlay_keeps_off_veil_windows_and_notes_stay_out_of_the_way`: through
    the real pipeline (off-screen source and stand-in window): the overlay's
    clip is the Veil window reported by sensing, follows 40 drag steps and a
    resize (prints median and max lag; asserts a median ≤ 40 ms, measured
    5 ms) and goes when the window hides. Then a heads-up note shows for its
    ~5 s on the primary monitor: visible, excluded from capture,
    no-activate, click-through, topmost, focus never moves, the overlay
    keeps off it, and it goes away by itself (skipped while an exclusive
    full-screen app runs).
- `cargo test -p veil-engine --test live_session -- --ignored --nocapture --test-threads=1`
  includes `covers_follow_scrolling_text_and_settle_after_it_stops`: a fake
  window scrolls lines of fake private data at 3–9 px per frame and stops; it
  reads the real output window and reports, per scroll, how much of the
  private text was covered while moving and how long after stopping every
  cover lined up.
- `cargo test --release -p veil-engine --test perf -- --ignored --nocapture --test-threads=1`:
  the CPU benchmark. It starts the real engine (`VEIL_HOME` in a temp
  folder) on a fake window that plays one workload after another (static,
  caret, spinner, video, typing, scroll, and a game: a moving picture over
  the whole window with a still HUD and chat box on panels) and prints, per
  workload, the
  engine's CPU share by thread, the work counters (frames, readbacks, tiles
  sent, OCR calls, cache hits), how long a new fake address took to be
  hidden, and how long its cover stayed after it left. Only the engine it
  started is measured. `VEIL_PERF_ONLY=<name>`
  runs one workload, `VEIL_PERF_SECONDS` sets its length,
  `VEIL_PERF_SOURCE=monitor` measures the real primary monitor instead,
  `VEIL_PERF_EXE=<path>` measures another engine build for comparison, and
  `VEIL_PERF_MAX_FPS`, `VEIL_PERF_MOTION_MS`, `VEIL_PERF_OCR_THREADS` set
  the `performance` settings, `VEIL_PERF_GAME_MODE` and `VEIL_PERF_SKIP`
  (0 or 1) `game.mode` and `game.skipMovingPictures`, `VEIL_PERF_PLAIN=1`
  leaves the drifting boxes out of the moving pictures. The stage never takes
  the focus, so game mode (which needs a focused game) doesn't engage in it;
  `VEIL_PERF_MOTION_MS=2000` reads every moving picture at game mode's
  pace instead. `VEIL_PERF_LOG=<filter>` sets the engine's
  log level and `VEIL_PERF_KEEP_LOGS=<dir>` keeps its log folder (counts
  and rects only, like every log; don't commit it).
- `cargo run -p veil-capture --example capture_demo -- --seconds 20 [--pick] [--shareable]`:
  protects the primary monitor with fake regions, a moving region, a pending
  area and a fake OCR; shows preview and outlines; exercises panic and pause;
  prints stats and events only.
