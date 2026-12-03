# Body Tracking and Auto-Aim Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The vision node detects people instead of faces and sends them to the turret over encrypted ESP-NOW; the user picks a person in the phone app and the turret follows them, with firing left to the user.

**Architecture:** `pedestrian_detect` replaces face detection in the vision pipeline; the existing IoU tracker tracks bodies. Tracks go to the phone in vision stream v2 (display) and to the turret as `turret_proto::Message::Targets` (control). The turret's `turret_core::auto_aim` turns the selected track into gimbal moves from the gimbal position at capture time; BLE protocol v4 adds the Auto-aim command, state fields and a Target lost event.

**Tech Stack:** Rust `no_std` crates (heapless, postcard, serde), ESP-IDF 5.5 via esp-idf-svc 0.53 (Wi-Fi, ESP-NOW, NimBLE), esp-dl `pedestrian_detect`, Angular 22 PWA (signals, Vitest).

**Spec:** `docs/superpowers/specs/2026-12-03-body-tracking-auto-aim-design.md`

## Global Constraints

- Auto-aim only moves the gimbal; nothing sent over ESP-NOW or the video WebSocket can arm, fire or move the gimbal directly.
- The aim point is never in the top part of a box where the head is.
- The turret never picks a new person by itself; ambiguity drops the selection.
- ESP-NOW and the vision softAP use Wi-Fi channel 1; `MAX_MESSAGE_SIZE` = 250.
- Build-time variables: `DART_LINK_KEY` (32 hex digits) on both nodes, `VISION_MAC` on the turret, `TURRET_MAC` on the vision node (`aa:bb:cc:dd:ee:ff`). Build-check values: `DART_LINK_KEY=000102030405060708090a0b0c0d0e0f VISION_MAC=02:00:00:00:00:01 TURRET_MAC=02:00:00:00:00:02`.
- Protocol changes go to the spec in `docs/architecture.md`, the Rust codec and the TypeScript codec in the same task, with the same byte vectors in both test suites.
- No code comments unless the code looks wrong but is not (CLAUDE.md).
- The turret's 5 ms control loop never blocks on the radio: callbacks only queue onto the existing `Input` channel.
- Every task leaves `cargo test && cargo clippy --all-targets -- -D warnings && cargo fmt --check` (root), both firmware builds and clippy, and `npm test -- --watch=false && npm run format:check && npm run build` (app) passing.

Command prefixes used below:
- `FW_ENV` = `. ~/export-esp.sh && TURRET_BLE_PASSKEY=000000 VISION_WIFI_PASSWORD=dart-vision-test DART_LINK_KEY=000102030405060708090a0b0c0d0e0f VISION_MAC=02:00:00:00:00:01 TURRET_MAC=02:00:00:00:00:02`
- `NPM` = `cd app && . ~/.nvm/nvm.sh && nvm use >/dev/null &&`

## Review Focus

1. **Duplicate, reordered or wrapped `Targets.seq`** (ESP-NOW retries, u16 wrap after ~3 h). Expect: an older or repeated seq is ignored, and a wrap from 65535 to 0 counts as newer. Tested in Task 5.
2. **A `Targets` message older than the position history** (queued, or auto-aim just enabled before any samples). Expect: no move, rather than a move from a wrong reference. Tested in Task 5 (`PositionHistory::at` returns `None`) and handled in Task 7.
3. **Frame size other than 320×240** (the planned OV2640). Expect: errors measured from `targets.width / 2`, `targets.height / 2`. Tested in Task 5.
4. **Tapping a box whose track has just vanished.** Expect: the turret reports Target lost after `lost_after_ms` and the app shows the notice. Tested in Task 5 (tick) and Task 8 (notice).
5. **BLE reconnect after a drop while auto-aim was on.** Expect: the turret comes back with auto-aim off and no selection. Handled in Task 7 (`RemoteLost`), with the app showing state from the turret (Task 8 test).

---

### Task 1: `turret-proto` Targets message and link credentials

**Files:**
- Modify: `crates/turret-proto/src/lib.rs`, `crates/turret-proto/Cargo.toml` (heapless 0.8 with `serde`)
- Modify: `docs/architecture.md` (Inter-node link section: no longer *open*; ESP-NOW unicast on channel 1, encrypted with `DART_LINK_KEY` as the local master key, peers by MAC, the message list)

**Interfaces:**
- Produces:
  - `pub const MAX_MESSAGE_SIZE: usize = 250;`
  - `pub const MAX_PEOPLE: usize = 8;`
  - `pub struct Person { pub track: u8, pub score: u8, pub x: u16, pub y: u16, pub w: u16, pub h: u16 }` (Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)
  - `pub struct Targets { pub seq: u16, pub age_ms: u16, pub width: u16, pub height: u16, pub people: heapless::Vec<Person, MAX_PEOPLE> }`
  - `Message::Targets(Targets)` added after `Heartbeat`
  - `pub const fn parse_mac(text: &str) -> [u8; 6]` and `pub const fn parse_key(text: &str) -> [u8; 16]`, panicking (so a bad `env!` fails the build) on anything but `xx:xx:xx:xx:xx:xx` / 32 hex digits, either case.

- [ ] **Step 1: Write failing tests** in `lib.rs`:

```rust
#[test]
fn full_targets_fit_one_esp_now_frame() {
    let person = Person { track: 255, score: 100, x: u16::MAX, y: u16::MAX, w: u16::MAX, h: u16::MAX };
    let people = heapless::Vec::from_slice(&[person; MAX_PEOPLE]).unwrap();
    let message = Message::Targets(Targets { seq: u16::MAX, age_ms: u16::MAX, width: 320, height: 240, people });
    let mut buffer = [0u8; MAX_MESSAGE_SIZE];
    let encoded = encode(&message, &mut buffer).unwrap();
    assert_eq!(decode(encoded).unwrap(), message);
}

#[test]
fn parses_mac_in_either_case() {
    assert_eq!(parse_mac("24:6F:28:aa:bb:0c"), [0x24, 0x6f, 0x28, 0xaa, 0xbb, 0x0c]);
}

#[test]
fn parses_key() {
    assert_eq!(parse_key("000102030405060708090a0b0c0d0e0f"), core::array::from_fn(|i| i as u8));
}

#[test]
#[should_panic]
fn rejects_short_mac() { parse_mac("24:6f:28:aa:bb"); }

#[test]
#[should_panic]
fn rejects_non_hex_key() { parse_key("000102030405060708090a0b0c0d0e0g"); }
```

- [ ] **Step 2: Run** `cargo test -p turret-proto` — expect compile errors (`Person`, `parse_mac` undefined).
- [ ] **Step 3: Implement** the types and const fns above.
- [ ] **Step 4: Run** `cargo test -p turret-proto && cargo clippy --all-targets -- -D warnings && cargo fmt --check` — expect PASS.
- [ ] **Step 5: Update** the Inter-node link section of `docs/architecture.md`, then commit: `git commit -m "Add Targets message and link credentials to turret-proto"`.

---

### Task 2: Vision stream v2 with person boxes (node, enrollment page and app)

**Files:**
- Modify: `crates/vision-core/src/stream.rs`, `firmware/vision/src/pipeline.rs` (`encode`), `firmware/vision/src/web/index.html` (accept version 2, draw kind 3 as a person box)
- Modify: `app/src/app/protocol/vision-stream.ts` (+ `.spec.ts`), `app/src/app/vision/overlay.ts` (+ spec), `app/src/app/ui/video-view.ts`, `app/src/app/vision/vision.spec.ts` (fixture version byte)
- Modify: `docs/architecture.md` (Vision stream protocol table: version 2, byte `kind` 0–3, `confidence` = detection score % for a person)

**Interfaces:**
- Produces (Rust): `pub const VERSION: u8 = 2;` `pub enum BoxKind { Face(Class), Person }`; `StreamFace` renamed `StreamBox { track: u8, kind: BoxKind, confidence: u8, rect: Rect }`; `MAX_STREAM_FACES` renamed `MAX_STREAM_BOXES`; `DecodeError::BadClass` renamed `BadKind`; `kind_code(BoxKind) -> u8`.
- Produces (TS): `STREAM_VERSION = 2`; `type BoxKind = 'unknown' | 'protected' | 'target' | 'person'`; `interface VisionBox { track; kind: BoxKind; confidence; x; y; width; height }`; `VisionFrame.boxes: VisionBox[]` (replaces `faces`); `describeBoxes(boxes)` (replaces `describeFaces`); `chestPoint(box: VisionBox, width: number, height: number): Point` in `overlay.ts`; `OVERLAY_TUNING.chestFraction = 0.3`, `OVERLAY_TUNING.shoulderRatio = 0.5`.

Shared byte vector (both suites):

```
FRAME_V2 = [0x02, 0x00, 0x02, 0x01, 0x40, 0x01, 0xF0, 0x00, 0x02,
            0x07, 0x02, 0x53, 0x64, 0x00, 0x32, 0x00, 0x3C, 0x00, 0x50, 0x00,   // face, target, 83 %, (100,50) 60×80
            0x04, 0x03, 0x4D, 0x28, 0x00, 0x14, 0x00, 0x50, 0x00, 0xC8, 0x00,   // person #4, 77 %, (40,20) 80×200
            0xFF, 0xD8]
```

- [ ] **Step 1: Write failing tests.** Rust: replace `FRAME` with `FRAME_V2` in `encodes_header_and_faces` / `decodes_header_faces_and_jpeg` (rename to `..._boxes`), with the second box `StreamBox { track: 4, kind: BoxKind::Person, confidence: 77, rect: Rect::new(40, 20, 120, 220) }`; `rejects_truncated_and_foreign_frames` expects `UnknownVersion(1)` for a version-1 frame and `BadKind(5)`. TS: the same vector in `vision-stream.spec.ts`, expecting `boxes[1]` = `{ track: 4, kind: 'person', confidence: 77, x: 40, y: 20, width: 80, height: 200 }` and an error for version 1. `overlay.spec.ts` (mirrors Task 5's `aim_point`, 320×240 image):

```ts
it('puts the chest 0.3 of a full body below its top', () =>
  expect(chestPoint(person(100, 20, 60, 200), 320, 240)).toEqual({ x: 130, y: 80 }));
it('uses the width for a body cut off at the bottom', () =>
  expect(chestPoint(person(80, 30, 160, 210), 320, 240)).toEqual({ x: 160, y: 110 }));
it('never goes above 0.3 of a cut-off box', () =>
  expect(chestPoint(person(100, 100, 80, 140), 320, 240)).toEqual({ x: 140, y: 142 }));
it('treats a box touching the top like a full body', () =>
  expect(chestPoint(person(100, 0, 60, 200), 320, 240)).toEqual({ x: 130, y: 60 }));
it('describes people', () => expect(describeBoxes([person(0, 0, 1, 1), person(5, 5, 1, 1)])).toBe('2 people'));
```

- [ ] **Step 2: Run** `cargo test -p vision-core stream` and `NPM npm test -- --watch=false` — expect failures.
- [ ] **Step 3: Implement** the Rust codec, then `pipeline.rs::encode` (faces map to `BoxKind::Face(track.identity.class())`), then the TS codec, `chestPoint` (offset = `chestFraction × h`, or `max(shoulderRatio × w, chestFraction × h)` when `y + h >= height`), and `video-view.ts`: person boxes in `--hazard` with a chest marker (the dashed circle style of `drawTorsoMarker`) and a `#track` label; face boxes as today. `index.html`: accept version 2, draw kind 3 boxes in its unknown colour.
- [ ] **Step 4: Run** the root checks, `cd firmware/vision && FW_ENV cargo build && cargo clippy -- -D warnings`, and `NPM npm test -- --watch=false && npm run format:check && npm run build` — expect PASS.
- [ ] **Step 5: Update** the stream table in `docs/architecture.md` and commit: `git commit -m "Vision stream v2 with person boxes"`.

---

### Task 3: Vision node runs person detection and sends Targets over ESP-NOW

**Files:**
- Modify: `firmware/vision/components/face/{idf_component.yml,CMakeLists.txt,face.cpp,include/face.h}` (`espressif/pedestrian_detect: "~0.3.4"`, `PRIV_REQUIRES … pedestrian_detect`)
- Modify: `firmware/vision/sdkconfig.defaults` (`CONFIG_PEDESTRIAN_DETECT_MODEL_IN_FLASH_RODATA=y`; confirm the exact symbol in the component's Kconfig)
- Modify: `firmware/vision/src/{face.rs,camera.rs,pipeline.rs,main.rs,console.rs,http.rs}`, `firmware/vision/Cargo.toml` (`turret-proto`)
- Create: `firmware/vision/src/link.rs`
- Modify: `crates/vision-core/src/config.rs` (`min_person_score: f32`, default 0.5; fix the test `CONFIG` in `track.rs`)
- Modify: `docs/architecture.md` (Vision node section and node diagram: person detection, faces parked), `CLAUDE.md` (vision build needs `DART_LINK_KEY` and `TURRET_MAC`, with the build-check values)

**Interfaces:**
- Consumes: `turret_proto::{Message, Targets, Person, encode, parse_mac, parse_key, MAX_MESSAGE_SIZE}` (Task 1); `vision_core::stream::{StreamBox, BoxKind}` (Task 2).
- Produces (C): `typedef struct person_detector person_detector_t; typedef struct { int16_t box[4]; float score; } person_box_t; person_detector_t *person_detector_new(void); size_t person_detect(person_detector_t *, const face_image_t *, person_box_t *out, size_t max);` wrapping `PedestrianDetect` and its `run(img)` result list.
- Produces (Rust, firmware): `face::PersonDetector::{new() -> Result<Self, EspError>, detect(&mut self, &Image) -> heapless::Vec<PersonDetection, MAX_FACES>}`, `PersonDetection { x0, y0, x1, y1: i16, score: f32 }` with `rect()`; `Frame::timestamp_us(&self) -> i64` (from `camera_fb_t.timestamp`); `Image::captured_us()`; `link::start(peer: [u8; 6], key: [u8; 16]) -> anyhow::Result<Link>` (after the softAP is up), `Link::send(&self, &Message)`, `Link::turret_heard_ms_ago(&self) -> Option<u32>`.

Design decisions for this task:
- **Parking faces:** `Vision` gets `faces: Option<Faces>` where `Faces { detector: Detector, embedder: Embedder }`, and `main` passes `None`. With `None`, the pipeline runs `PersonDetector`, filters on `min_person_score`, feeds the tracker, skips recognition, and every enroll request fails with `"recognition is off"` (the HTTP layer already reports `Failed { reason }`). People are not loaded; the card is still mounted. The face path still compiles unchanged for `Some`.
- **Targets:** after each detected frame, `link.send(&Message::Targets(..))` with tracks that have a detection, `seq` incrementing and wrapping, `age_ms = (esp_timer_get_time() − captured_us) / 1000` saturated to `u16`, and the image size. Sent whether or not a phone is watching.
- **Link:** ESP-NOW on the existing softAP interface, peer `TURRET_MAC` with `encrypt: true`, `lmk: DART_LINK_KEY`, channel 1. The receive callback ignores other MACs and records the time of the last turret `Heartbeat`. A thread sends `Heartbeat { node: Vision, uptime_ms }` every 500 ms.
- **Console:** `status` adds `turret heard N ms ago` or `turret not heard`; new `boxes` prints each current track as `#id cx,cy wxh` (used for the units-per-pixel calibration in Task 7).

- [ ] **Step 1: Write the failing host test** for the new config field: `VisionConfig::default().min_person_score == 0.5`, in `config.rs`. Run `cargo test -p vision-core`: expect a compile error.
- [ ] **Step 2: Add the field**, fix `track.rs`'s test `CONFIG`, and run the root checks: expect PASS.
- [ ] **Step 3: Implement** the C shim, the bindings, `PersonDetector`, frame timestamps, the parked-faces pipeline, `link.rs`, the console additions, and the `env!` constants in `main.rs` (`TURRET_MAC`, `DART_LINK_KEY`, parsed with Task 1's const fns).
- [ ] **Step 4: Build:** `cd firmware/vision && FW_ENV cargo build && cargo clippy -- -D warnings`. Expect PASS. Then check the image fits the app partition in `partitions.csv`. If it does not, stop and report the sizes.
- [ ] **Step 5: Hardware check (user).** Flash the vision node. Re-tune `track_iou` if a walking person keeps getting new track ids. Expect:
  - `status` shows about 5–7 fps, with detect time around 125 ms.
  - The app's video shows a box and chest marker on a person at 2–5 m.
  - `boxes` lists that person.
  - The enrollment page still shows the stream, and enrolling fails with "recognition is off".

  Record the measured fps in the commit message.
- [ ] **Step 6: Update** the Vision node section, the node diagram and `CLAUDE.md`, then commit: `git commit -m "Vision node detects people and sends Targets over ESP-NOW"`.

---

### Task 4: Turret ESP-NOW receiver and the radio coexistence gate

**Files:**
- Create: `firmware/turret/src/link.rs`
- Modify: `firmware/turret/src/{main.rs,ble.rs,turret.rs}`, `firmware/turret/Cargo.toml` (`turret-proto`), `firmware/turret/sdkconfig.defaults` (Wi-Fi + coexistence; PSRAM only if RAM is short)
- Modify: `crates/turret-core/src/command.rs` (console `link` → `Command::Link`)
- Modify: `CLAUDE.md` (turret build needs `DART_LINK_KEY` and `VISION_MAC`)

**Interfaces:**
- Consumes: Task 1's `parse_mac`, `parse_key`, `Message`, `decode`.
- Produces:
  - `turret::Input::Vision { message: turret_proto::Message, at: std::time::Instant }`.
  - `link::start(modem: WifiModem<'static>, inputs: Sender<Input>, peer: [u8; 6], key: [u8; 16]) -> anyhow::Result<()>`.
  - `ble::start` now takes the Bluetooth half of `Modem::split()`. Check esp-idf-hal 0.53 for the exact type names.
  - `Command::Link`.

Behaviour:
- Wi-Fi runs in station mode, started but never connected, on channel 1 (`esp_wifi_set_channel(1, WIFI_SECOND_CHAN_NONE)` after start).
- ESP-NOW peer `VISION_MAC`, encrypted with `DART_LINK_KEY`.
- The receive callback drops frames from other MACs and frames that fail to decode, then sends `Input::Vision`.
- A thread sends `Heartbeat { node: Turret, .. }` every 500 ms.
- The control loop records `last_vision_ms` for any vision message, plus a `Targets` count.
- `link` prints `vision heard N ms ago, M targets/s`, measured over the last second.

- [ ] **Step 1: Write the failing parser test** in `command.rs`: `parse("link") == Ok(Command::Link)`. Run `cargo test -p turret-core command`: expect FAIL.
- [ ] **Step 2: Add `Command::Link`** and its parse arm, plus a firmware match arm that prints the link line. Run the root checks: expect PASS.
- [ ] **Step 3: Implement** `link.rs`, the modem split, `Input::Vision` handling and the `env!` constants. Build: `cd firmware/turret && FW_ENV cargo build && cargo clippy -- -D warnings`. Expect PASS. Log free internal RAM at startup, as the vision node does.
- [ ] **Step 4: Hardware gate (user). This decides whether the plan continues.**
  - Setup: both nodes flashed; the phone bonded to the turret over BLE and on the vision video; a person in view so Targets flow at about 6 Hz; the joystick moving the gimbal now and then.
  - Pass: 10 minutes with no BLE disconnect; `link` showing 5 or more targets/s throughout; at least 30 KB of internal RAM free.
  - If it fails: enable PSRAM (`CONFIG_SPIRAM=y`, `CONFIG_SPIRAM_MODE_OCT=y`, `CONFIG_SPIRAM_TRY_ALLOCATE_WIFI_LWIP=y`), tune coexistence, and retry once.
  - If it still fails: **stop and report to the user.** The spec leaves the fallback to them.
- [ ] **Step 5: Update** `CLAUDE.md` and commit: `git commit -m "Turret receives vision messages over ESP-NOW next to BLE"`, recording the gate result.

---

### Task 5: `turret_core::auto_aim` — aim point, position history and the follow logic

**Files:**
- Create: `crates/turret-core/src/auto_aim.rs`
- Modify: `crates/turret-core/src/lib.rs`, `crates/turret-core/Cargo.toml` (`turret-proto`), `crates/turret-core/src/config.rs` (`TurretConfig.auto_aim: AutoAimConfig`)

**Interfaces:**
- Consumes: `turret_proto::{Targets, Person}`; `config::GimbalConfig` / `AxisLimits::clamp`.
- Produces:

```rust
pub struct AutoAimConfig {
    pub pan_units_per_px: f32,   // 0.6, measured in Task 7
    pub tilt_units_per_px: f32,  // 0.6
    pub gain: f32,               // 0.8
    pub dead_band_px: u16,       // 4
    pub lost_after_ms: u64,      // 600
    pub crowd_margin: f32,       // 0.25 of the selected box's width
    pub max_size_jump: f32,      // 0.4 relative height change
    pub max_jump: f32,           // 0.5 of the selected box's width, centre movement
    pub min_speed: u16,          // 20
    pub max_speed: u16,          // 1000
    pub chest_fraction: f32,     // 0.3
    pub shoulder_ratio: f32,     // 0.5
    pub default_interval_ms: u32, // 170
}
pub fn aim_point(person: &Person, width: u16, height: u16, config: &AutoAimConfig) -> (f32, f32);
pub struct PositionHistory { /* 64 samples */ }
impl PositionHistory {
    pub fn push(&mut self, at_ms: u64, position: (u16, u16));
    pub fn at(&self, at_ms: u64) -> Option<(u16, u16)>; // nearest sample within 50 ms, else None
    pub fn clear(&mut self);
}
pub struct Move { pub pan: u16, pub tilt: u16, pub pan_speed: u16, pub tilt_speed: u16 }
pub enum Step { Hold, Move(Move), Lost(u8) }
pub struct AutoAimStatus { pub on: bool, pub selected: Option<u8>, pub in_view: bool }
pub struct AutoAim { /* config, on, selected, last box, last seen ms, last seq, interval */ }
impl AutoAim {
    pub fn new(config: AutoAimConfig) -> Self;
    pub fn set(&mut self, on: bool, track: Option<u8>, now_ms: u64); // off clears the selection
    pub fn turn_off(&mut self);
    pub fn status(&self) -> AutoAimStatus;
    pub fn on_targets(&mut self, targets: &Targets, at_capture: (u16, u16), gimbal: &GimbalConfig, now_ms: u64) -> Step;
    pub fn tick(&mut self, now_ms: u64) -> Option<u8>; // Some(track) once when lost by timeout; selection cleared, `on` kept
}
```

Rules `on_targets` implements, in order:
1. If `seq` is not newer than the last one (compare as `(seq.wrapping_sub(last) as i16) > 0`), return `Hold`.
2. Update the interval estimate (an exponential moving average of the time between messages).
3. If auto-aim is off or nothing is selected, return `Hold`.
4. If the selected track is absent, return `Hold`. `tick` handles the timeout.
5. If the selection is ambiguous, clear it and return `Lost(track)`. It is ambiguous when another box overlaps the selected box or comes within `crowd_margin × w` of it, or, compared with the previous box of this track, the height changes by more than `max_size_jump` or the centre moves more than `max_jump × w`.
6. Compute the error from `aim_point` to the image centre (`width / 2`, `height / 2`). If both axes are within `dead_band_px`, return `Hold`.
7. Otherwise return `Move`:
   - target = `at_capture + gain × error × units_per_px`, rounded and clamped with the axis limits; +x raises pan and +y raises tilt.
   - speed per axis = `|target − current| × 1000 / interval_ms`, clamped to `min_speed..=max_speed`.

- [ ] **Step 1: Write failing tests** (320×240 frame, default config, `GimbalConfig` from `TurretConfig::default()`; `person(track, x, y, w, h)` and `targets(seq, people)` helpers):

```rust
#[test] fn chest_of_full_body() { assert_eq!(aim_point(&person(1, 100, 20, 60, 200), 320, 240, &CFG), (130.0, 80.0)); }
#[test] fn chest_of_body_cut_at_bottom_uses_width() { assert_eq!(aim_point(&person(1, 80, 30, 160, 210), 320, 240, &CFG), (160.0, 110.0)); }
#[test] fn chest_never_above_fraction_of_cut_box() { assert_eq!(aim_point(&person(1, 100, 100, 80, 140), 320, 240, &CFG), (140.0, 142.0)); }
#[test] fn chest_of_box_touching_top() { assert_eq!(aim_point(&person(1, 100, 0, 60, 200), 320, 240, &CFG), (130.0, 60.0)); }
#[test] fn chest_of_box_touching_both_edges() { assert_eq!(aim_point(&person(1, 85, 0, 150, 240), 320, 240, &CFG), (160.0, 75.0)); }

#[test] fn history_returns_nearest_sample() // push (0,(500,450)), (20,(510,450)); at(14) == Some((510,450))
#[test] fn history_is_none_when_too_old_or_empty() // empty -> None; after pushes at 1000.., at(500) == None
#[test] fn history_keeps_the_last_64() // push 100 samples 20 ms apart; at(0) == None, at(99*20) == Some(..)

#[test] fn off_holds() // set(false, ..); on_targets(..) == Step::Hold
#[test] fn centred_person_holds() // chest at (160,120) ± 3 px -> Hold
#[test] fn person_right_of_centre_raises_pan() // chest at x = 200, y = 120, at_capture (500, 450): Move { pan: 519, tilt: 450, .. } (500 + 0.8·40·0.6 = 519.2)
#[test] fn person_below_centre_raises_tilt() // chest 40 px below centre -> tilt 469
#[test] fn move_is_clamped_to_gimbal_limits() // at_capture tilt 598, person far below -> tilt 600
#[test] fn speed_covers_the_move_in_one_interval() // first message: |19| * 1000 / 170 = 111 -> pan_speed 111
#[test] fn uses_the_frame_size_not_320x240() // width 640, height 480, chest at (360, 240) -> pan 519
#[test] fn stale_or_duplicate_seq_holds() // seq 5 then 5 then 4 -> second and third Hold
#[test] fn seq_wrap_counts_as_newer() // seq 65535 then 0 -> second processed (Move)
#[test] fn overlapping_person_drops_selection() // selected (100,20,60,200), other (140,20,60,200) -> Lost(1); status().selected == None, status().on
#[test] fn nearby_person_drops_selection() // other starts 10 px right of the selected box (< 0.25·60 = 15) -> Lost
#[test] fn people_apart_keep_selection() // other 100 px away -> Move/Hold, selection kept
#[test] fn size_jump_drops_selection() // height 200 then 290 -> Lost
#[test] fn position_jump_drops_selection() // centre moves 40 px (> 0.5·60) -> Lost
#[test] fn missing_track_times_out() // set at 0; targets without it at 100, 300; tick(599) == None; tick(601) == Some(1); tick(700) == None
#[test] fn no_targets_at_all_times_out() // set(true, Some(1), 0); tick(601) == Some(1)
#[test] fn turn_off_clears_everything() // status() == AutoAimStatus { on: false, selected: None, in_view: false }
```

- [ ] **Step 2: Run** `cargo test -p turret-core auto_aim`: expect a compile failure.
- [ ] **Step 3: Implement** `auto_aim.rs` and `TurretConfig.auto_aim` with the defaults above. Use `f32` maths; `libm` is not needed for `abs` or rounding, so use `(x + 0.5) as i32` on non-negative values, or `f32::round` from `core` if the toolchain has it.
- [ ] **Step 4: Run** the root checks: expect PASS.
- [ ] **Step 5: Commit:** `git commit -m "Add auto-aim follow logic to turret-core"`.

---

### Task 6: BLE protocol v4 (Rust codec, TypeScript codec, console)

**Files:**
- Modify: `crates/turret-core/src/{remote.rs,command.rs}`, `firmware/turret/src/turret.rs` (temporary match arm and snapshot fields only)
- Modify: `app/src/app/protocol/turret-protocol.ts` (+ spec), `app/src/app/link/command-queue.ts` (+ spec)
- Modify: `docs/architecture.md` (BLE protocol: version 4, State table bytes 12–13 and flag bits 3–5, op `0x07`, event `0x06`; console table: `auto`, `link`)

**Interfaces:**
- Produces (Rust):
  - `PROTOCOL_VERSION = 4`, `STATE_LEN = 14`.
  - `Command::AutoAim { on: bool, track: Option<u8> }`.
  - `StateSnapshot` gains `vision_link: bool`, `auto_aim: bool`, `target_in_view: bool` and `selected_track: Option<u8>`.
  - `RemoteEvent::TargetLost { track: u8 }`.
  - Console: `auto on [id]` and `auto off`.
- Produces (TS):
  - `PROTOCOL_VERSION = 4`.
  - Command `{ op: 'auto-aim'; on: boolean; track: number | null }`.
  - `TurretState` gains `visionLink`, `autoAim`, `targetInView` and `selectedTrack: number | null`.
  - Event `{ kind: 'target-lost'; track: number }`.
  - `CommandQueue` replaces a queued `auto-aim` with a newer one, as it does for `aim`.

Shared byte vectors:

```
AUTO_AIM_ON_4   = [0x07, 0x01, 0x04]   -> AutoAim { on: true,  track: Some(4) }
AUTO_AIM_ON     = [0x07, 0x01, 0xFF]   -> AutoAim { on: true,  track: None }
AUTO_AIM_OFF    = [0x07, 0x00, 0xFF]   -> AutoAim { on: false, track: None }
malformed: [0x07, 0x00, 0x04] (off with a track), [0x07, 0x02, 0xFF], [0x07, 0x01]
STATE_V4  = [0x04, 0x3F, 0x00, 0x98, 0x3A, 0x50, 0x00, 0x02, 0xC2, 0x01, 0x00, 0x00, 0x04, 0x00]
            armed, ready, switch, link, auto-aim, in view; 15000 mV, 80 %, pan 512, tilt 450, track 4
STATE_V4_IDLE: same with flags 0x07 and byte 12 = 0xFF -> autoAim false, selectedTrack null
TARGET_LOST_4 = [0x06, 0x04]
```

- [ ] **Step 1: Write failing tests** in `remote.rs`, `command.rs` (`parse("auto on 4")`, `parse("auto on")`, `parse("auto off")`, and `parse("auto")` returning `Err(Missing(..))`), `turret-protocol.spec.ts` (encode/decode the vectors above; a version-3 state throws `UnsupportedProtocolVersion`) and `command-queue.spec.ts` (two queued `auto-aim` collapse to the newer one).
- [ ] **Step 2: Run** `cargo test -p turret-core` and `NPM npm test -- --watch=false`: expect failures.
- [ ] **Step 3: Implement** both codecs and the console parse. In the firmware, add an arm `Command::AutoAim { .. } => println!("auto-aim not available yet")` and fill the new snapshot fields with `false` / `None`. Task 7 replaces both.
- [ ] **Step 4: Run** the root checks, the turret firmware build and clippy, and the app checks: expect PASS.
- [ ] **Step 5: Update** `docs/architecture.md` and commit: `git commit -m "BLE protocol v4: auto-aim command, state and target lost event"`.

---

### Task 7: Turret follows the selected person

**Files:**
- Create: `firmware/turret/src/tracking.rs`
- Modify: `firmware/turret/src/{turret.rs,gimbal.rs}`, `crates/turret-core/src/{scs.rs,config.rs}`
- Modify: `docs/architecture.md`:
  - Targeting loop and Safety requirements: the assisted-manual mode, written as the spec's "Safety model" bullets.
  - The new units-per-pixel calibration procedure.
  - `TurretConfig` mentions.

**Interfaces:**
- Consumes: Task 5 `AutoAim`, `PositionHistory`, `Step`, `Move`, `AutoAimStatus`; Task 6 `Command::AutoAim`, the snapshot fields and `RemoteEvent::TargetLost`; Task 4 `Input::Vision`.
- Produces:
  - `scs::PRESENT_POSITION: u8 = 56`.
  - `scs::position(status: &Status) -> Option<u16>`: big-endian, `None` unless exactly 2 data bytes.
  - `AxisLimits::logical_position(&self, servo: u16) -> u16`: the inverse of `servo_position`, saturating at 0 and `SERVO_MAX`.
  - `Gimbal::present_position(&self) -> Result<(u16, u16), ReplyError>`, in logical units.

Behaviour, all in `tracking.rs` and called from `Turret::run`:
- **Sampling.** While the vision link is up (any vision message within 1500 ms), read the present position every 20 ms into `PositionHistory`. Log read failures at most once a second and skip that sample.
- **On `Targets`:**
  - capture time = `at` (in loop ms) − `age_ms`.
  - Look the capture time up in the history. If it returns `None`, skip the message.
  - Pass the result to `AutoAim::on_targets`.
  - On `Move`: call `gimbal.move_to`, update `state.gimbal`, and send `MoveFailed` on error, as manual moves do.
  - On `Lost`: send `TargetLost` and log it.
- **Every loop:** call `AutoAim::tick`, and send `TargetLost` if it returns a track.
- **Turning auto-aim off:**
  - `Command::Move` (BLE or console) turns it off before moving.
  - `Input::RemoteLost` turns it off.
  - `Command::AutoAim { on, track }` calls `set`.
- **Snapshot fields:**
  - `vision_link` = link up.
  - `auto_aim`, `selected_track` and `target_in_view` come from `AutoAim::status()`.
- **Console:** `status` adds `auto-aim on/off, following #id / waiting / no selection, vision link up/down`.

Units-per-pixel calibration procedure (document it in `docs/architecture.md`):
1. Put a person or a high-contrast mark in view, run `boxes` on the vision console, and note the centre x.
2. Pan by +50 with `P;…` and run `boxes` again. `pan_units_per_px` = 50 / (pixel shift).
3. Repeat with tilt for `tilt_units_per_px`.
4. Set both in `TurretConfig::default()`.

- [ ] **Step 1: Write failing host tests:**
  - `scs.rs`: `position` of a status with data `[0x01, 0xF4]` is `Some(500)`; with one byte it is `None`; `read(1, PRESENT_POSITION, 2)` matches the packet `[0xFF, 0xFF, 0x01, 0x04, 0x02, 0x38, 0x02, 0xBE]`.
  - `config.rs`: `PAN.logical_position(545) == 512`, `PAN.logical_position(10) == 0`, and the round trip `logical_position(servo_position(p)) == p` for p in 0..=990.
- [ ] **Step 2: Run** `cargo test -p turret-core`: expect FAIL.
- [ ] **Step 3: Implement** the helpers, then `Gimbal::present_position`, `tracking.rs` and the loop wiring. Remove Task 6's placeholder arm.
- [ ] **Step 4: Run** the root checks, the turret firmware build and clippy: expect PASS.
- [ ] **Step 5: Hardware check (user).**
  1. Calibrate units per pixel with the procedure and commit the values.
  2. Disarmed, run `auto on <id>` with a person walking slowly across the room. Expect the gimbal to follow with the chest near the crosshair, and no oscillation once they stop.
  3. Two people crossing: expect `target lost` in the log and the gimbal holding.
  4. `P;…` during auto-aim: expect auto-aim off.
  5. Unplug the vision node: expect `target lost` within about 600 ms.
  6. Tune `gain` and `dead_band_px` if needed.
- [ ] **Step 6: Update** `docs/architecture.md` and commit: `git commit -m "Turret follows the selected person"`, including the calibrated values.

---

### Task 8: App auto-aim toggle, tap to select and safety off-switches

**Files:**
- Create: `app/src/app/aim/auto-aim.ts`, `app/src/app/aim/auto-aim.spec.ts`
- Modify: `app/src/app/turret/turret.ts` (+ spec), `app/src/app/vision/overlay.ts` (+ spec), `app/src/app/ui/video-view.ts`, `app/src/app/ui/aim-pad.ts`
- Modify: `docs/architecture.md` (app table and safety behaviours; roadmap: a done step for body tracking and auto-aim before step 5, with step 5 reduced to autonomous engagement)

**Interfaces:**
- Consumes: Task 6's TS protocol; Task 2's `VisionBox`, `chestPoint`; `Vision`, `isStale`.
- Produces:
  - `Turret.setAutoAim(on: boolean, track: number | null): void`.
  - The hidden-page handler pushes `disarm` first and then `auto-aim off`. `disarm` empties the queue, so this order keeps the off command.
  - `toImagePoint(clientX, clientY, rect: { left; top; width; height }, imageWidth, imageHeight): Point | null` in `overlay.ts`. It accounts for `object-fit: contain` letterboxing and returns `null` outside the image.
  - `boxAt(boxes: readonly VisionBox[], point: Point): VisionBox | null`: the smallest person box containing the point.
  - The `AutoAim` service (`@Service()`):

```ts
readonly available: Signal<boolean>; // turret connected && state.visionLink && vision.connection() === 'live'
readonly on: Signal<boolean>;        // turret.state()?.autoAim === true
readonly selected: Signal<number | null>;
readonly notice: Signal<string | null>; // 'Tap a person' while on with no selection; 'Target lost' for 2 s after a target-lost event
toggle(): void;            // off -> on: exactly one person in the latest frame selects it, otherwise on with null; on -> off
select(track: number): void; // only while on
```

  - The service also polls every 250 ms. While `on()` is true and the video is not live or `isStale(vision.receivedAt(), now)`, it sends `setAutoAim(false, null)` once, until the state shows auto-aim off.

- [ ] **Step 1: Write failing tests:**
  - `auto-aim.spec.ts`, with the fake links and fake timers as in `vision.spec.ts`:
    - toggling on with one person sends `{ op: 'auto-aim', on: true, track: 4 }`;
    - with two people it sends track `null` and the notice is 'Tap a person';
    - `select(7)` while off sends nothing;
    - a stale video while on sends off once;
    - a `target-lost` event shows 'Target lost', which clears after 2 s;
    - after a reconnect, a state with auto-aim off reads `on() === false` (Review Focus 5).
  - `turret.spec.ts`: hiding the page while armed with auto-aim on sends disarm and then auto-aim off.
  - `overlay.spec.ts`:
    - `toImagePoint` on a 640×240 element showing a 320×240 image maps clientX 320 to x 160 and clientX 50 to `null` (letterbox);
    - `boxAt` picks the smaller of two nested boxes and ignores face boxes.
- [ ] **Step 2: Run** `NPM npm test -- --watch=false`: expect failures.
- [ ] **Step 3: Implement** the service and helpers, then the UI:
  - `video-view.ts`:
    - an "Auto-aim" toggle button absolutely positioned top-right in `.frame`, `aria-pressed` set from `on()`, disabled unless `available()`;
    - canvas click → `toImagePoint` → `boxAt` → `select`;
    - the selected track drawn in `--fire` with a thicker outline, others in `--hazard`;
    - `notice()` shown through the existing notice element when nothing else is shown.
  - `aim-pad.ts`: `start()` calls `turret.setAutoAim(false, null)` first when `turret.state()?.autoAim`.
- [ ] **Step 4: Run** `NPM npm test -- --watch=false && npm run format:check && npm run build`: expect PASS.
- [ ] **Step 5: Hardware check (user)** on the phone:
  - toggle on with one person and watch it follow;
  - with two people, tap one and watch it follow that one;
  - touch the joystick and check auto-aim turns off;
  - leave the Wi-Fi and check auto-aim turns off within about 1 s;
  - switch apps and check it disarms and auto-aim turns off.
- [ ] **Step 6: Update** `docs/architecture.md` and commit: `git commit -m "App auto-aim toggle and tap to select a person"`.
