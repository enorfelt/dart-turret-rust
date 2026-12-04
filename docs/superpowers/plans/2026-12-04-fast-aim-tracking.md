# Fast Aim Tracking Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Give the turret the selected person's position at the camera's frame rate and 20–40 ms old, instead of about 6 Hz and 100–125 ms old, with the current GC0308 camera.

**Architecture:** The vision node splits into a `camera` thread (core 0), the existing detection `vision` thread (core 1) and an `encode` thread (core 0). The turret announces the selected track with a new `Message::Follow`. A host-tested template tracker in `vision_core::fast` follows the selected person's torso in every camera frame and sends one-person `Targets`; each detection re-anchors and corrects it. The turret stops resetting its estimate on captures older than the estimate.

**Tech Stack:** Rust (stable host workspace, `no_std` crates; `esp` toolchain firmware on ESP-IDF via `esp-idf-svc`), postcard over ESP-NOW.

**Spec:** `docs/superpowers/specs/2026-12-04-fast-aim-tracking-design.md`

## Global Constraints

- Host checks from the repo root: `cargo test && cargo clippy --all-targets -- -D warnings && cargo fmt --check`.
- Firmware checks need the Xtensa env and test secrets:
  - turret: `cd firmware/turret && . ~/export-esp.sh && TURRET_BLE_PASSKEY=000000 DART_LINK_KEY=000102030405060708090a0b0c0d0e0f VISION_MAC=02:00:00:00:00:01 cargo build && cargo clippy -- -D warnings` (same variables for clippy)
  - vision: `cd firmware/vision && . ~/export-esp.sh && VISION_WIFI_PASSWORD=dart-vision-test DART_LINK_KEY=000102030405060708090a0b0c0d0e0f TURRET_MAC=02:00:00:00:00:02 cargo build && cargo clippy -- -D warnings`
- No code comments by default (`CLAUDE.md`); only where code looks wrong but is not.
- Hardware-independent logic goes in `crates/` with unit tests; firmware files only wire it up.
- `Message::Follow` is appended after the existing `Message` variants so `Heartbeat` and `Targets` keep their postcard tags. A message stays within `MAX_MESSAGE_SIZE` (250).
- Link timeout 1.5 s; heartbeat and `Follow` repeat 500 ms.
- Detection may get up to about 10 ms slower; more than that means using a third camera frame buffer instead of a copy (spec anti-goal).
- The tracker never hands the selection to another person: when unsure it sends nothing.
- Safety requirements in `docs/architecture.md` are not weakened. `Follow` cannot arm, fire or move the gimbal.
- `docs/architecture.md` is updated in the task that changes the behaviour it describes.
- Commit on `main` after each task (the repository's practice), ending messages with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Do not push.

## Review Focus

1. **Vision node reboots mid-follow:** the turret keeps announcing; the new tracker starts in Waiting and anchors on the next detection. Test in Task 6 (`fresh_tracker_waits_for_a_detection_after_select`).
2. **Person far away, box tiny:** no template is taken from a few pixels; the tracker stays Waiting and auto-aim uses detection only. Test in Task 5 (`tiny_box_does_not_anchor`).
3. **Person walks off the frame edge:** the search window clamps to the image, no panic, and tracking stops. Test in Task 5 (`patch_leaving_the_frame_stops_without_panicking`).
4. **Person standing behind the barrel line:** the template is taken above row `view_bottom_fraction × height`. Test in Task 5 (`template_stays_above_the_barrel_line`).
5. **Detection result for a frame older than the tracker's history:** re-anchor at the detection instead of applying a bogus correction. Test in Task 6 (`detection_older_than_the_history_reanchors`).

---

### Checkpoint 0: baseline on hardware

- [ ] With both boards connected and running today's firmware, read `status` on the vision console (COM5) with no phone watching and with the phone streaming, and `status` on the turret console (COM4) while auto-aim follows the user. Over WSL: a PowerShell `System.IO.Ports.SerialPort` script, `DtrEnable`/`RtsEnable` false, send `status\r`, read after ~1.5 s (see the memory note on serial consoles). Record fps, capture, detect and encode ms, and turret `Targets` per second in the Task 1 commit message.

---

### Task 1: Pipeline the vision node (camera, vision, encode threads)

**Files:**
- Create: `firmware/vision/src/frames.rs`
- Modify: `firmware/vision/src/pipeline.rs` (start, `Pipeline::run`, `frame`, `process`, `record`, `Stats`)
- Modify: `firmware/vision/src/main.rs` (module list)
- Modify: `firmware/vision/src/console.rs` (`status` line)
- Modify: `docs/architecture.md` (vision node paragraph at "each QVGA frame goes:")

**Interfaces:**
- Produces: `frames::Slot<T>` with `fn new() -> Self`, `fn put(&self, value: T) -> Option<T>` (returns the value it replaced), `fn take(&self) -> T` (blocks until a value is present), `fn is_empty(&self) -> bool`. `frames::Pool` of `Image` buffers: `fn new(count: usize) -> Self`, `fn get(&self) -> Option<Image>` (non-blocking), `fn give(&self, image: Image)`.
- Produces: `Stats::camera_fps: f32`.
- Produces: a `camera` thread function in `pipeline.rs`, `fn run_camera(camera: Camera, shared: Arc<Shared>, frames: Arc<Frames>)`, where `Frames` holds `detect: Slot<Image>`, `encode: Slot<EncodeJob>` and `pool: Pool`. Task 8 extends it.

Firmware-only task: verified by build, clippy and Checkpoint 1.

- [ ] **Step 1: Implement `Slot<T>` and `Pool` in `frames.rs`** with `std::sync::{Mutex, Condvar}`; the pool is a `Mutex<Vec<Image>>` filled with 3 `Image::default()` at start.

- [ ] **Step 2: Split the pipeline.**
  - `pipeline::start` takes the `Camera` out of `Vision` and spawns `camera` pinned to `Core::Core0` (priority 8, stack 8 KiB in PSRAM via `ThreadSpawnConfiguration` like today), `encode` pinned to `Core::Core0` (priority 4, stack 16 KiB) and the existing `vision` thread on `Core::Core1`.
  - `camera` loop: `capture()`; if `frames.detect.is_empty()` and `frames.pool.get()` gives a buffer, `copy_from` the frame into it and `put` it in `detect` (give back any replaced image); drop the frame; count frames for `camera_fps` (exponential average as `record` does).
  - `vision` loop: handle requests as today, then `frames.detect.take()`; run today's `process` without the encode; afterwards, if `shared.viewers() > 0`, put `EncodeJob { image, boxes: Vec<StreamBox>, flags: u8 }` in `encode` (give any replaced job's image back to the pool), otherwise give the image back. The `FreeRtos::delay_ms(1)` and its comment can go: blocking in `take` lets core 1's idle task run.
  - `encode` loop: `take()` a job, encode JPEG at `JPEG_QUALITY`, build the stream message with today's `encode` (header + boxes + JPEG) and `publish`; record `encode_ms` and `jpeg_bytes`; give the image back.
  - `Pipeline::encode` takes the boxes and flags from the job instead of `self.tracker`, so the stream shows the boxes of the frame it shows.
  - `Stats::fps` stays the detection rate (time between detections); `capture_ms` becomes the wait for a frame in `detect`.

- [ ] **Step 3: Console `status`** prints `camera {:.1} fps, detect {:.1} fps, wait {} ms, detect {} ms, send {} ms, encode {} ms, …` (keep the rest of today's line).

- [ ] **Step 4: Update `docs/architecture.md`**: replace the single-thread chain with the three threads, which core each runs on, that the stream runs at the detection rate, and the new `status` fields.

- [ ] **Step 5: Build and clippy the vision firmware** (Global Constraints). Expected: `Finished`, no warnings. Run the host checks too (unchanged, must stay green).

- [ ] **Step 6: Commit**

```bash
git add firmware/vision docs/architecture.md
git commit -m "Split the vision node into camera, detection and encode threads"
```

### Checkpoint 1: pipeline on hardware

- [ ] The user rebuilds and flashes the vision firmware with the real secrets (`cargo run` or `scripts/flash.ps1 -Firmware vision`). Read `status` with and without the phone streaming. Pass: detect fps with the phone streaming is within 10 % of without; detect ms at most ~10 ms above Checkpoint 0; camera fps reported. If detect ms grew more, stop and replace the copy with a third camera frame buffer handed to detection before going on.

---

### Task 2: `Follow` message and the turret announcing the selection

**Files:**
- Modify: `crates/turret-proto/src/lib.rs` (`Message`, tests)
- Create: `crates/turret-core/src/follow.rs`; Modify: `crates/turret-core/src/lib.rs`
- Modify: `firmware/turret/src/link.rs`, `firmware/turret/src/main.rs`, `firmware/turret/src/turret.rs`
- Modify: `docs/architecture.md` (Inter-node link: message list)

**Interfaces:**
- Produces: `turret_proto::Message::Follow { track: Option<u8> }`, the last variant.
- Produces: `turret_core::follow::Announcer` with `pub const PERIOD_MS: u64 = 500`, `fn new() -> Self`, `fn poll(&mut self, now_ms: u64, selected: Option<u8>) -> Option<Option<u8>>`: `Some(selected)` when it should be sent now (first call, a change, or `PERIOD_MS` since the last send), else `None`.
- Produces: `turret::Turret::selected: Arc<AtomicU8>` written every loop pass with the follow target (`u8::MAX` for none); `link::start(..., selected: Arc<AtomicU8>)`.

- [ ] **Step 1: Write the failing tests**

In `turret-proto`:
```rust
#[test]
fn follow_round_trips_and_keeps_existing_tags() {
    for track in [Some(3), None] {
        let mut buffer = [0u8; MAX_MESSAGE_SIZE];
        let bytes = encode(&Message::Follow { track }, &mut buffer).unwrap();
        assert_eq!(decode(bytes).unwrap(), Message::Follow { track });
    }
    let mut buffer = [0u8; MAX_MESSAGE_SIZE];
    let heartbeat = Message::Heartbeat { node: NodeId::Turret, uptime_ms: 1 };
    assert_eq!(encode(&heartbeat, &mut buffer).unwrap()[0], 0);
    let mut buffer = [0u8; MAX_MESSAGE_SIZE];
    assert_eq!(encode(&Message::Follow { track: None }, &mut buffer).unwrap()[0], 2);
}
```

In `turret-core::follow`:
- `first_poll_sends`: `Announcer::new().poll(0, None) == Some(None)`.
- `unchanged_selection_waits_for_the_period`: after `poll(0, Some(3))`, `poll(499, Some(3)) == None`, `poll(500, Some(3)) == Some(Some(3))`.
- `change_sends_at_once`: after `poll(0, Some(3))`, `poll(20, Some(4)) == Some(Some(4))`, then `poll(40, None) == Some(None)`.

- [ ] **Step 2: Run** `cargo test -p turret-proto -p turret-core follow`. Expected: compile errors for the missing variant and module.

- [ ] **Step 3: Implement** the variant and `Announcer` (fields `last: Option<Option<u8>>`, `sent_ms: u64`).

- [ ] **Step 4: Run** the host checks. Expected: all pass.

- [ ] **Step 5: Wire the turret firmware.**
  - `main.rs` creates `Arc<AtomicU8>` (`u8::MAX`), passes a clone to `link::start` and keeps one in `Turret`.
  - The control loop stores `status.selected.filter(|_| status.on).unwrap_or(u8::MAX)` from `state.tracking.status()` each pass (`Ordering::Relaxed`).
  - The heartbeat thread wakes every 20 ms; sends `Heartbeat` every `HEARTBEAT_PERIOD` as today, and `Follow { track }` whenever `Announcer::poll(uptime_ms(), selected)` returns `Some`.

- [ ] **Step 6: Update `docs/architecture.md`** Inter-node link: list `Follow { track }` from the turret (sent on change and every 500 ms; it only names the person the vision node tracks quickly; it cannot arm, fire or move the gimbal).

- [ ] **Step 7: Build and clippy the turret firmware.** Expected: no warnings.

- [ ] **Step 8: Commit** `"Announce the auto-aim selection to the vision node"`.

### Task 3: Vision node receives `Follow`

**Files:**
- Modify: `firmware/vision/src/link.rs`, `firmware/vision/src/console.rs`

**Interfaces:**
- Consumes: `Message::Follow` (Task 2).
- Produces: `Link::follow(&self) -> Option<u8>`: the last announced track, `None` if none was announced, the last says none, or it is older than 1 500 ms.

- [ ] **Step 1: Implement** in the receive callback: on `Message::Follow { track }` from the turret, store `track.unwrap_or(u8::MAX)` in an `AtomicU8` and the time in an `AtomicU32`, next to `turret_heard_ms` (a `Follow` also counts as hearing the turret).
- [ ] **Step 2: Console `status`** prints `follow #id` / `follow none` from `Link::follow`.
- [ ] **Step 3: Build and clippy the vision firmware.** Expected: no warnings.
- [ ] **Step 4: Commit** `"Show the turret's auto-aim selection on the vision node"`.

### Checkpoint 2: selection on hardware

- [ ] The user flashes both firmwares. Select a person in the app with auto-aim on; vision `status` shows `follow #id` within 0.5 s; auto-aim off shows `follow none`; powering the turret off shows `follow none` after 1.5 s. Turret behaviour is unchanged.

---

### Task 4: Half-resolution luma image (`vision_core::luma`)

**Files:**
- Create: `crates/vision-core/src/luma.rs`; Modify: `crates/vision-core/src/lib.rs`

**Interfaces:**
- Produces: `pub struct Luma { pub width: u16, pub height: u16, pub pixels: alloc::vec::Vec<u8> }` (row-major, `width × height` bytes), `Luma::default()`, `fn at(&self, x: u16, y: u16) -> u8`, and `fn fill_half_from_rgb565be(&mut self, rgb: &[u8], width: u16, height: u16)`: output size `width / 2 × height / 2`, each output pixel from the 2 × 2 block (average or top-left sample, builder's call), luma `(77 r + 150 g + 29 b) / 256` with r, g, b scaled to 0–255 as `Image::mean_luma` does. Reuses the `pixels` allocation.

- [ ] **Step 1: Write the failing tests**
  - `white_is_255_and_black_is_0`: 4 × 2 frame of `0xFF,0xFF` gives 2 × 1 of `[255, 255]`; `0x00,0x00` gives `[0, 0]`.
  - `pure_green_matches_mean_luma_weights`: `0x07,0xE0` gives `149`.
  - `odd_sizes_round_down`: 5 × 3 input gives a 2 × 1 output.
  - `refilling_a_smaller_frame_shrinks_it`: fill 8 × 8 then 4 × 4; `pixels.len() == 4`.
- [ ] **Step 2: Run** `cargo test -p vision-core luma`. Expected: compile error (module missing).
- [ ] **Step 3: Implement** `luma.rs`.
- [ ] **Step 4: Run** the host checks. Expected: pass.
- [ ] **Step 5: Commit** `"Add half-resolution luma frames for fast tracking"`.

### Task 5: Template tracker core: anchor, track, confidence (`vision_core::fast`)

**Files:**
- Create: `crates/vision-core/src/fast.rs`; Modify: `crates/vision-core/src/lib.rs`, `crates/vision-core/src/config.rs`

**Interfaces:**
- Consumes: `Luma` (Task 4), `Rect` (full-resolution pixel coordinates, as the detector gives them).
- Produces in `VisionConfig` (with these defaults): `fast_search_px: u16 = 12` (half-res), `fast_max_mad: u8 = 20`, `fast_distinct_ratio: f32 = 0.8`, `fast_max_misses: u8 = 5`, `fast_template_max_px: u16 = 24`, `fast_template_min_px: u16 = 6`, `fast_max_correction: f32 = 1.0` (box widths), `view_bottom_fraction: f32 = 0.73` (mirrors `AutoAimConfig::view_bottom_fraction`).
- Produces: `pub struct FastTracker`, `fn new() -> Self`, and for this task:
  - `fn anchor(&mut self, track: u8, rect: Rect, frame: &Luma, captured_us: i64, config: &VisionConfig) -> bool`: takes the template; `false` (and stays unanchored) when the template would be smaller than `fast_template_min_px` on a side.
  - `fn track(&mut self, frame: &Luma, captured_us: i64, config: &VisionConfig) -> Option<Rect>`: the moved box for an accepted match, `None` otherwise; after `fast_max_misses` rejections in a row it unanchors.
  - `fn following(&self) -> Option<u8>`: the anchored track.

**Algorithm decisions the tests do not fully pin:**
- Template region in full-res box coordinates: x from `x0 + w/4` to `x1 - w/4`, y from `y0 + 0.25 h` to `y0 + 0.6 h`, clipped to `y < view_bottom_fraction × frame height (full res)`, then halved; if larger than `fast_template_max_px` on a side, keep the central `fast_template_max_px` square.
- Prediction: last position plus the last displacement scaled by the ratio of capture-time gaps (constant velocity); first frame after anchoring predicts no motion.
- Search: every offset within `±fast_search_px` of the prediction whose template fits inside the frame; score = sum of absolute differences. Best = lowest; accept when `best / area <= fast_max_mad` and `best <= fast_distinct_ratio × second`, where `second` is the lowest score at an offset more than 3 px (Chebyshev, half-res) from the best. No candidate offsets (template fully off-frame) counts as a rejection.
- The returned box is the anchored box size moved by the template's displacement × 2.

- [ ] **Step 1: Write the failing tests** with a helper `scene(width, height, background: u8, patches: &[(i32, i32, u32)]) -> Luma` that draws 20 × 20 deterministic pseudo-random textured patches (seeded LCG, values 40–220) at half-res positions on a flat background, and a helper `person_box_around(patch_x, patch_y) -> Rect` returning the full-res box whose template region lands on the patch.
  - `follows_a_textured_patch_moving_right`: anchor at frame 0; patch moves +3 half-res px per frame for 8 frames (33 ms apart); every `track` returns `Some(rect)` with `rect.x0` within 2 px of `box.x0 + 6 × i`.
  - `rejects_a_flat_wall`: anchor on a flat region; `track` returns `None` each frame; after `fast_max_misses` frames `following() == None`.
  - `identical_copy_nearby_is_not_followed`: a second identical patch 10 half-res px away appears; `track` returns `None`, never a box on the copy.
  - `different_patch_nearby_does_not_steal_the_track`: a patch with another seed 10 px away; `track` stays on the original within 2 px.
  - `occlusion_unanchors_after_misses`: patch removed for `fast_max_misses` frames; `following() == None`.
  - `tiny_box_does_not_anchor`: a 16 × 30 full-res box; `anchor` returns `false`, `following() == None`.
  - `patch_leaving_the_frame_stops_without_panicking`: patch moves +6 px per frame until past the right edge; no panic; eventually `following() == None`.
  - `template_stays_above_the_barrel_line`: a box from y 100 to 239 in a 320 × 240 frame with `view_bottom_fraction` 0.73; anchoring succeeds and moving only the rows below 175 (full res) does not change `track`'s result.
- [ ] **Step 2: Run** `cargo test -p vision-core fast`. Expected: compile errors (module missing).
- [ ] **Step 3: Implement** `fast.rs` per the decisions above. Keep a small ring (16 entries) of `(captured_us, Rect)` for the boxes it returned; Task 6 uses it.
- [ ] **Step 4: Run** the host checks. Expected: pass.
- [ ] **Step 5: Commit** `"Add a template tracker for the selected person"`.

### Task 6: Template tracker: selection, detection correction, lifecycle

**Files:**
- Modify: `crates/vision-core/src/fast.rs`

**Interfaces:**
- Consumes: Task 5's `FastTracker`.
- Produces:
  - `pub struct ReportedTrack { pub id: u8, pub rect: Rect, pub detected: bool, pub score: u8 }`.
  - `pub enum Outcome { Off, Waiting, Anchored, Corrected { dx: i16, dy: i16 }, Kept, Dropped }`.
  - `fn select(&mut self, track: Option<u8>)`: unanchors when the track changes or becomes `None`.
  - `fn on_detection(&mut self, tracks: &[ReportedTrack], frame: &Luma, captured_us: i64, config: &VisionConfig) -> Outcome`, where `frame` is the luma of the detected frame:
    - no selection: `Off`;
    - selected id absent from `tracks`: unanchor, `Waiting`;
    - present, `detected == false`: `Kept` if anchored, else `Waiting`;
    - detected, not anchored: `anchor(...)`; `Anchored` or `Waiting` if it was too small;
    - detected, anchored: find the ring entry with the same `captured_us` (within 5 ms). None found: re-anchor at the detection, `Anchored`. Found: `(dx, dy)` = detection box centre − ring box centre; if `hypot > fast_max_correction × detection width`, unanchor, `Dropped`; else shift the current box by `(dx, dy)`, re-take the template from `frame` at the detection box, `Corrected { dx, dy }`.
  - `fn state(&self) -> State` with `#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)] pub enum State { #[default] Off, Waiting(u8), Following(u8) }` (`Copy` and `Default` because the firmware's `Stats` derives both).
  - `fn score(&self) -> u8`: the last detection score of the followed track.

- [ ] **Step 1: Write the failing tests** (reuse Task 5's helpers)
  - `off_without_a_selection`: `on_detection` with tracks → `Outcome::Off`; `state() == State::Off`.
  - `waits_until_the_selected_track_is_detected`: `select(Some(3))`, report with only id 2 → `Waiting`; `track` → `None`.
  - `anchors_on_first_detection_of_the_selection`: report with id 3 detected → `Anchored`; `state() == State::Following(3)`; `score()` equals the reported score.
  - `missed_detection_keeps_following`: anchored; report with id 3 `detected: false` → `Kept`; `track` still follows.
  - `detection_corrects_drift_at_its_own_frame`: anchor at t0, track t1..t4; report for t2 with a box 4 px right of the ring's t2 box → `Corrected { dx: 4, dy: 0 }`; the next `track` result is about 4 px further right than without the report.
  - `large_disagreement_drops_the_anchor`: report for t2 offset by more than the box width → `Dropped`; `state() == State::Waiting(3)`.
  - `detection_older_than_the_history_reanchors`: report with a `captured_us` before every ring entry → `Anchored` at the detected box.
  - `track_dropped_by_the_iou_tracker_drops_the_anchor`: anchored; report without id 3 → `Waiting`; `following() == None`.
  - `changing_the_selection_drops_the_anchor`: anchored on 3; `select(Some(4))` → `state() == State::Waiting(4)`; `select(None)` → `State::Off`.
  - `fresh_tracker_waits_for_a_detection_after_select`: `FastTracker::new()`, `select(Some(3))`, `track` → `None`, `state() == State::Waiting(3)`.
- [ ] **Step 2: Run** `cargo test -p vision-core fast`. Expected: the new tests fail to compile (missing items).
- [ ] **Step 3: Implement** the items above.
- [ ] **Step 4: Run** the host checks. Expected: pass.
- [ ] **Step 5: Commit** `"Re-anchor and correct the fast tracker from detections"`.

### Task 7: Turret ignores older captures for its estimate

**Files:**
- Modify: `crates/turret-core/src/auto_aim.rs` (`AutoAim::measure`, tests)
- Modify: `docs/architecture.md` (Assisted manual, step 4)

**Interfaces:**
- Consumes/produces: unchanged public API (`on_targets`, `follow`).

- [ ] **Step 1: Write the failing tests**
  - `older_capture_does_not_reset_the_estimate`: feed 10 frames 170 ms apart of a person moving +10 px per frame (as `coasts_briefly_then_rests_when_frames_stop` does), then one `Targets` with the next `seq`, arriving 20 ms later with `age_ms` 300 and the person 40 px left; `follow` at that time returns the same `Move` as a twin `AutoAim` that never received the stale message.
  - `older_capture_still_counts_for_the_jump_check`: a stale message (older capture) whose box jumped more than `max_jump` box widths → `on_targets` returns `Some(1)`.
  - `older_capture_keeps_the_person_in_view`: after a stale message `status().in_view` is true and `tick` at `stale_arrival + lost_after_ms - 1` returns `None`.
- [ ] **Step 2: Run** `cargo test -p turret-core older_capture`. Expected: the first test fails (estimate reset), the others may pass already; note which.
- [ ] **Step 3: Implement** in `measure`: when an estimate exists and `captured_ms < estimate.captured_ms`, return without changing it; the reset branch only handles no estimate or a gap over `lost_after_ms`.
- [ ] **Step 4: Run** the host checks. Expected: pass, including the existing simulation tests.
- [ ] **Step 5: Update `docs/architecture.md`** Assisted manual step 4: a capture older than the estimate (a detection arriving after fresher fast-tracker updates) counts for the sequence, in view and the jump check but does not change the estimate.
- [ ] **Step 6: Commit** `"Keep the aim estimate when a detection arrives after fresher updates"`.

### Task 8: Run the fast tracker on the vision node

**Files:**
- Modify: `firmware/vision/src/pipeline.rs` (camera thread, detection report, `send_targets`, `Stats`)
- Modify: `firmware/vision/src/link.rs` (`send_targets`, shared `seq`)
- Modify: `firmware/vision/src/console.rs` (`status`)
- Modify: `docs/architecture.md` (vision node, inter-node link `Targets`, `VisionConfig` tunables)

**Interfaces:**
- Consumes: `Slot`/`Pool`/`run_camera` (Task 1), `Link::follow` (Task 3), `Luma` (Task 4), `FastTracker`, `ReportedTrack`, `Outcome`, `State` (Tasks 5–6).
- Produces: `Link::send_targets(&self, people: heapless::Vec<Person, MAX_PEOPLE>, width: u16, height: u16, captured_us: i64) -> anyhow::Result<()>`, which assigns `seq` from one `Arc<AtomicU16>` shared by all senders and computes `age_ms` as today. The vision thread's existing `send_targets` uses it.
- Produces: `DetectionReport { captured_us: i64, tracks: heapless::Vec<ReportedTrack, MAX_TRACKS> }`, sent by the vision thread over an `mpsc` channel to the camera thread after every detection.
- Produces `Stats` fields: `aim_hz: f32`, `match_us: u32`, `fast_state: State`, `last_correction: Option<(i16, i16)>`.

- [ ] **Step 1: Camera thread.**
  - Fill a `Luma` (half res) from every frame.
  - When it hands a frame to detection, copy that luma into `detection_luma` with the frame's `captured_us`.
  - Drain `DetectionReport`s: if a report's `captured_us` matches `detection_luma`, call `on_detection(&report.tracks, &detection_luma, ...)`; record `Corrected` offsets in `Stats`.
  - Each frame: `tracker.select(link.follow())`. If `track` returns a box, send one `Person` (selected id, `tracker.score()`, the box clamped to the frame as `person` does) with `Link::send_targets`; time the match for `match_us`; count sends for `aim_hz`.
- [ ] **Step 2: Vision thread** sends the `DetectionReport` (every track: id, rect, `detection.is_some()`, score) after `self.tracker.update`.
- [ ] **Step 3: Console `status`** adds `aim {:.1} Hz, match {} µs, following #id | waiting for #id | off, last correction dx,dy px`.
- [ ] **Step 4: Update `docs/architecture.md`**: the fast tracker in the vision node paragraph (what it tracks, anchoring, confidence, correction, barrel line), `Targets` now also sent per camera frame with only the selected person and one shared `seq`, and the new `VisionConfig` tunables with their defaults.
- [ ] **Step 5: Build and clippy both firmwares and run the host checks.** Expected: all pass, no warnings.
- [ ] **Step 6: Commit** `"Track the selected person in every camera frame on the vision node"`.

### Checkpoint 3: success criteria on hardware

- [ ] The user flashes both firmwares. With auto-aim on, the user walks normally across the view for a few minutes, stops suddenly a few times, and walks past another person once. Read turret `status` (`Targets` per second) and vision `status` (aim Hz, match µs, state, corrections) over the consoles.
- [ ] **Pass** (agreed in the spec): at least 10 `Targets` per second for the selected person; at most one selection drop per minute of normal walking and never a swap to another person; visibly less overshoot when stopping. Tune `fast_*` thresholds first. If tuning cannot reach this, stop and bring it back to the user to switch to approach B.
