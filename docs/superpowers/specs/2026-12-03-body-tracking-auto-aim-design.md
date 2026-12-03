# Body tracking and auto-aim

## Why

Face recognition on the vision node only works within about a metre with the GC0308, so in practice it does nothing. Whole people are about ten times taller than faces and can be detected much further away. The user wants the turret to follow a person they pick in the phone app, with firing left to them.

## What the user asked for (2026-12-03)

- Detect human bodies instead of faces. Face detection and recognition are turned off for now.
- With several people in view, the user selects one on the video in the phone app.
- The turret auto-aims at the selected person. Firing stays with the user.
- Auto-aim can be switched on and off.
- The turret closes the loop over the ESP-NOW link (approach B below), not the phone.

## Goals

- The turret follows a walking person smoothly with the target's chest near the crosshair.
- Selection by tapping a person on the video; the turret never switches to another person by itself, including when the tracker might have swapped two people (it drops the selection instead).
- The tracking maths lives in `turret-core` and is host-tested.
- The ESP-NOW link built here is the one roadmap step 5 builds autonomous mode on.

Non-goals: autonomous firing; any fire gating based on tracking; range or drop compensation (roadmap step 3); keeping face recognition running beside body detection; following someone running.

Anti-goals: the turret moving when nobody is watching the video (phone hidden, link lost); the turret aiming at a head; anything sent over ESP-NOW or the video link that can fire or arm.

## Approaches

- **A. The phone closes the loop.** Body boxes in the video stream, the app turns the selected box into ordinary Aim commands over BLE. No turret firmware change, but longer latency (frame age plus BLE) and the control maths in TypeScript.
- **B. The turret closes the loop over ESP-NOW** (chosen by the user). The vision node sends every tracked person to the turret over ESP-NOW; the app selects a person and switches auto-aim over BLE; the turret steers. About 50–100 ms less latency than A, the maths in Rust, and it builds the link roadmap step 5 needs. Roughly three times the work of A.
- C. Sending the selection to the vision node over the video WebSocket. Rejected: the video link stays display-only.

## Safety model: assisted manual

Auto-aim is a new mode between manual and autonomous. `docs/architecture.md` gets a section for it and the safety requirements are amended to say which rules apply to which mode; nothing in the existing rules is removed.

- Auto-aim only moves the gimbal. It never arms, fires, or changes the fire sequencer. Firing is the existing Fire command from the user, unchanged.
- In manual and assisted-manual mode the operator is responsible for what is fired at, as today. "No fire on uncertainty", the torso offset gate and the lidar range gate stay requirements of autonomous mode (roadmap step 5).
- The aim point is on the chest, below the head (see Aim point). The turret never aims at a head.
- The turret stops following, holds its position and turns auto-aim's selection off when: the selected person is lost, the ESP-NOW link goes stale, the BLE link drops, or any manual Aim command arrives. It never picks a new person by itself.
- The app turns auto-aim off when the page is hidden, as it already disarms.
- ESP-NOW messages carry boxes and heartbeats only; there is no message type that arms, fires or moves the gimbal directly.

## Design

### Vision node

**Detector.** `espressif/pedestrian_detect` (model `PICO_S8_V1`, 224×224 int8 input, about 125 ms per frame on the S3 per Espressif's readme) replaces the face detector in the pipeline. It depends on esp-dl `~3.3.14`, which satisfies `human_face_detect`'s `~3.3.0`, so both components can stay in `idf_component.yml`. The face shim (`components/face`) grows a person-detect entry point next to the face ones, returning boxes and scores.

**Face code is parked, not deleted.** The pipeline no longer creates the face embedder or runs recognition or enrollment. `vision-core`'s identity, gallery, enrollment and people modules and their tests stay as they are. The enrollment page and its JSON API stay served but report recognition as off (`/api/enrollment` and the enroll endpoints answer with a clear "recognition is off" failure). Builder's call how exactly to park it, as long as the default build only runs bodies and the face crates keep building and passing their tests.

**Tracker.** The existing IoU tracker (`vision_core::track`) tracks bodies unchanged. Bodies move further between frames at about 6 fps than faces did, so `VisionConfig` gets its own `min_person_score` and the `track_iou` default is re-tuned on hardware. Track ids are what the user selects, so they must not be reused while a track lives (already true) and should not come back quickly after one is dropped (true: ids increase and wrap at 256).

**Stream protocol version 2.** The 11-byte box layout stays; the `class` byte becomes `kind`: 0 unknown face, 1 protected face, 2 target face, 3 person. For a person, `confidence` is the detection score in %. Header byte 1 bit 0 (recognition on) is 0 while faces are parked. Version 1 is no longer produced; the app accepts 2 only. Spec, `vision_core::stream` and `app/src/app/protocol/vision-stream.ts` change together with matching byte vectors.

**ESP-NOW sender.** After each detected frame, the node sends a `Targets` message to the turret whether or not a phone is watching. A `Heartbeat` goes every 500 ms in both directions so each side can see the link.

### ESP-NOW link (`turret-proto`)

- Both nodes run Wi-Fi on channel 1: the vision node as today's softAP, the turret in station mode, started but never connected. ESP-NOW and BLE share the turret's radio through ESP-IDF's software coexistence.
- Unicast, encrypted. Each firmware takes the peer's MAC and a shared 16-byte local master key at build time (`DART_LINK_KEY` on both, `VISION_MAC` on the turret, `TURRET_MAC` on the vision node), checked at compile time like the existing passkey and password. Both consoles print the node's own MAC at startup. Messages from any other MAC are dropped.
- `turret-proto` messages (postcard), `MAX_MESSAGE_SIZE` raised to 250 (the ESP-NOW v1 payload limit):
  - `Heartbeat { node, uptime_ms }` (exists).
  - `Targets { seq: u16, age_ms: u16, width: u16, height: u16, people: heapless::Vec<Person, 8> }` with `Person { track: u8, score: u8, x: u16, y: u16, w: u16, h: u16 }`. `age_ms` is the time from frame capture (the camera frame buffer's timestamp) to sending, so the turret can place the frame on its own clock as receive time − `age_ms` without clock sync.

### Turret

**BLE protocol version 4.**
- New command `0x07 Auto-aim`: `on u8` (0 off, 1 on), `track u8` (`0xFF` none). Off clears the selection. On with `0xFF` means "on, waiting for a selection"; on with a track id selects that person. A track id that is not in the following `Targets` messages is accepted and reported lost after `lost_after_ms`, like any other missing track.
- State grows from 12 to 14 bytes: flags bit 3 vision link up, bit 4 auto-aim on, bit 5 selected person in view; byte 12 selected track (`0xFF` none); byte 13 reserved, 0. Still within the 20-byte limit.
- New event `0x06 Target lost` with `track u8`.
- Spec, `turret_core::remote` and `turret-protocol.ts` change together with matching byte vectors; the app refuses version 3.

**Behaviour.**
- Auto-aim works armed or disarmed, so it can be tried with the flywheels off.
- With auto-aim on and a selected person in the latest `Targets`, every new `Targets` message produces one gimbal move (below). Between messages the gimbal is not commanded.
- Lost: the selected track is missing from `Targets` for `lost_after_ms` (default 600 ms, about three detections), or no `Targets` has arrived for that long. The turret sends Target lost, clears the selection, keeps auto-aim on and holds position, so the user can tap another person.
- Ambiguous: the IoU tracker can hand the selected track id to another person when two people cross or one hides the other. The turret treats the selection as lost (same handling as above) when, in a `Targets` message, another person's box overlaps the selected box or comes within `crowd_margin` of it (default a quarter of the selected box's width), or the selected box changes height by more than `max_size_jump` (default 40 %) or moves its centre by more than `max_jump` (default half its width) since the previous message. Chosen by the user (2026-12-03) over accepting id swaps: following the wrong person without a new tap is worse than having to tap again. The rules live in `turret_core::auto_aim` with host tests for crossing, overlapping, a sudden size jump, a sudden position jump, and two people standing apart (no loss).
  - *Changed by the user after testing on hardware (2026-12-03):* the overlap and `crowd_margin` part is removed. With a close, seated person (a box about 180 px wide) a chair detected as a person 16 px away dropped the selection over and over, while the track id never changed. The tracker matches by overlap, so an id can only pass to another person with a size or position jump, which the jump check still catches.
- A manual Aim command (BLE or console `P;…`) turns auto-aim off before it moves the gimbal. A BLE disconnect turns it off, alongside the existing disarm.
- Console: `status` reports auto-aim, the selected track and the link; a new `link` command prints the peer's last heartbeat and the `Targets` rate.

**Where the gimbal was when the frame was taken.** The camera is on the tilt stage, so a pixel error is relative to where the gimbal pointed at capture, which is up to ~150 ms before the message arrives. While the vision link is up (so the history already covers a frame captured just before auto-aim is switched on), the control loop reads both servos' present position (SCS register 56, 2 bytes) every 20 ms into a ring buffer of about one second and looks up the position at capture time. Using an absolute target from that position, rather than adding the error to the current position, stops the loop from overshooting by re-applying an error the gimbal has already corrected.

**Control maths (`turret_core::auto_aim`, host-tested).** Inputs: the `Targets` message, the selected track, the gimbal position at capture, and the config. Output: a move (pan, tilt, speeds) or nothing.
- Aim point in the image: see below.
- Error from the image centre in pixels; nothing is sent inside a dead band (`dead_band_px`, default 4).
- Target = position at capture + gain × error × units per pixel, per axis (higher pan turns right with +x; higher tilt points down with +y), clamped to the gimbal limits.
- Speed chosen so the move takes about one detection interval, clamped to `min_speed`/`max_speed`, so motion is continuous instead of stop-and-go.
- Tunables in `TurretConfig::auto_aim`: `pan_units_per_px`, `tilt_units_per_px`, `gain` (default 0.8), `dead_band_px`, `lost_after_ms`, `max_size_jump`, `max_jump`, speed limits, aim-point fractions.

**Units per pixel** come from a measurement on the turret, not from the lens datasheet: with the turret pointed at a high-contrast mark, move pan by a known number of units and read how far the mark moves in the image; same for tilt. The plan includes a console helper or a documented procedure for this; builder's call which.

### Aim point

The aim point is on the box's vertical centre line, `chest_fraction` (default 0.3) of the box height below its top: a full standing body's chest, clear of the head in the top ~15 %.

A person close to the camera is often cut off at the bottom of the image, and then 0.3 of the box height can fall on the face. When the box touches the bottom edge of the image, the aim point is instead `top + shoulder_ratio × width` (default ratio 0.5, about the head height below the head's top), and never higher than 0.3 of the box height. When the box touches the top edge, the head may be out of frame; the aim point is 0.3 of the height as usual. The host tests cover a full body, a body cut off at the bottom, a body cut off at the top, and a box touching both edges. The builder may refine these numbers on real frames; the rule "never in the top part of the box where the head is" is fixed.

### App

- `vision-stream.ts` decodes version 2 and person boxes.
- Video view draws each person's box and a chest marker computed with the same rule as the turret (the app copy is display-only and mirrors `TurretConfig::auto_aim`'s fractions, like `AIM_TUNING` mirrors the gimbal limits).
- An **Auto-aim** toggle in the video overlay, enabled only while the turret reports the vision link up. On with exactly one person in view selects that person; with several, the overlay says "Tap a person". Tapping a person's box while auto-aim is on selects them. Tapping while it is off does nothing.
- The selected box is highlighted from the turret's State (selected track), not from the local tap, so what the user sees is what the turret is following. Target lost shows a short notice in the overlay.
- Moving the joystick while auto-aim is on sends Auto-aim off before the first Aim. The turret enforces the same rule.
- Hiding the page sends Auto-aim off, next to the existing disarm.
- The video going stale (no frame for `STALE_AFTER_MS`, 500 ms) or the stream closing also sends Auto-aim off, so the turret does not follow anyone while the phone has dropped off the `DART Vision` network. This is enforced in the app only, like the hidden-page rule; the turret does not know who is watching. *(Designer's call.)*

### Docs

`docs/architecture.md`: node diagram labels (person detect), vision node section (detector, parked faces), inter-node link (no longer *open*: ESP-NOW, keys, messages), video stream (person boxes, chest marker), targeting loop and safety requirements (assisted-manual mode), BLE and vision stream protocol tables, app table, roadmap (a new step for this work before step 5, and step 5 reduced to autonomous engagement). `CLAUDE.md` build commands get the new build-time variables, with test values for build checks.

## Constraints

- One 2.4 GHz radio on each board. ESP-NOW, the vision softAP and BLE all share channel 1 and time-share the radio; expect some jitter. The turret's internal RAM must fit Wi-Fi next to NimBLE; the Freenove board has octal PSRAM if needed (builder's call to enable it).
- The turret's 5 ms control loop must not block: the ESP-NOW receive callback only queues messages onto the existing input channel, and position reads go through the same UART as moves and take well under 1 ms each.
- Detection rate sets the loop rate (about 6 fps expected without face recognition and with JPEG encode only while a phone is watching).
- No range compensation: the chest is placed at the image centre, not where the dart lands. Parallax is a few pixels at range; drop is roadmap step 3.

## Radio risk first

The turret has only ever run BLE. Wi-Fi station mode plus ESP-NOW next to NimBLE is unproven on this board, for both internal RAM and coexistence, and every BLE drop disarms. The plan's first step is therefore a throwaway radio spike on the turret: NimBLE bonded to the phone, Wi-Fi station on channel 1, ESP-NOW messages from the vision node at 6–10 Hz, the app's joystick sending Aim. Stay connected for 10 minutes without a BLE drop, and check free internal RAM. If it fails even with PSRAM enabled and coexistence tuned, stop and bring the options back to the user (the phone closes the loop, a wired UART link, or accepting a weaker BLE link). The plan does not prepare for any of them in advance. *(Designer's call.)*

## Left to the builder

- How the face pipeline is parked (above).
- Console helper vs written procedure for units per pixel.
- Whether to enable PSRAM on the turret.
- Exact tunable defaults, re-tuned on hardware.
- Order of work, as long as each step leaves both firmwares and the app building and the host tests passing.
