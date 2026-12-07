# Architecture

Status: design proposal. Decisions marked *open* are settled in the roadmap step that needs them.

The mechanical design is the [Dart-Turret](https://www.printables.com/model/338574) (2-axis gimbal, two brushless flywheels, servo dart pusher), printed unchanged except for the ESC holders, which are replaced by `hardware/turret-pdb/tools/esc_holder.py` to fit 35 × 17 mm ESCs. The firmware is rewritten in Rust on ESP-IDF (`esp-idf-svc`), manual control moves to our own BLE protocol and phone app, and autonomous targeting is added on top.

## Nodes

```
        ┌──────────────────────────┐   ESP-NOW (postcard, turret-proto)   ┌──────────────────────────┐
        │ Vision node (ESP32-S3)   │ ───────────── targets ─────────────▶ │ Turret controller (S3)   │
        │ camera + PSRAM           │ ◀──────────── status ─────────────── │                          │
        │ person detect, faces off │                                      │ gimbal, flywheels,       │
        └────────────┬─────────────┘                                      │ pusher, lidar, BLE       │
                     │ Wi-Fi softAP                                       └────────────┬─────────────┘
                     │ video, display only                                             │ BLE (bonded, binary)
                     │                                                          ┌──────┴──────┐
                     └─────────────────────────────────────────────────────────▶│ Phone PWA   │
                                                                                └─────────────┘
```

### Turret controller (`firmware/turret`)

| Function | GPIO | Interface | Notes |
|---|---|---|---|
| Pan/tilt | TX 14, RX 21 | 2x Waveshare SC15 on UART1 through a level shifter and a Feetech TTLinker, 1 Mbaud, Feetech SCS protocol, IDs 0 (pan) / 1 (tilt) | `REG_WRITE` both, then broadcast `ACTION` so the axes move together; positions clamped to the measured limits in `TurretConfig` (pan 0–990, tilt 375–600; higher pan turns right, higher tilt points down), and pan trimmed by +33 so that 512 points forward |
| Flywheels | 17, 18 | 2x ESC, 1000–2000 µs at 50 Hz via LEDC (14-bit) | Standard RC range, unlike the original 500–1000 µs; **calibrate the ESCs to it before the first spin-up** |
| Pusher | 41 | RC servo, 50 Hz via LEDC, 5 V signal through the level shifter | Retracted 500 µs, extended 1140 µs, measured on the printed pusher with `pusher <µs>`. The 640 µs of travel takes the servo longer than the original 333 µs, so pushing and retracting get 450 ms each |
| Range | RX 6, TX 7 | TFmini Plus on UART2, 115200 8N1 | 9-byte frames `0x59 0x59 distL distH strL strH tempL tempH checksum`, 0.1–12 m (step 3) |
| Dart speed | 42 | IR light gate, any-edge GPIO interrupt | Time between the two edges over a 70 mm dart gives km/h |
| Battery | 1 | 4S Li-ion through a 39k/8k2 divider to ADC1_CH0 | 16.8 V reads ≈ 2.92 V. ADC1, so readings keep working with Wi-Fi and ESP-NOW on. Read every 5 s while the flywheels are idle; below 3.3 V per cell, or below 10 V (a reversed or dead cell), `arm` is refused and an armed turret disarms. Below 5 V counts as no pack (USB power) and does not block arming |
| Arm switch | 47 | Input with pull-up, closed to GND when on | Second pole of the switch cuts the pusher servo's supply. `arm` is refused while it is off, and turning it off disarms; on needs 50 ms without bounce |
| Manual control | – | BLE peripheral (NimBLE), bonded with a passkey | See [BLE protocol](#ble-protocol) |

The controller board is a Freenove ESP32-S3 WROOM (octal PSRAM, so GPIO 33–37 are unavailable and 38–40 go to the SD slot). Pins are assigned in one place, `firmware/turret/src/board.rs`; power, wiring and parts are in [wiring.md](wiring.md), and two stacked controller boards, made by JLCPCB, are in `hardware/turret-pdb`. Timings, pulse ranges, gimbal limits, battery constants and the auto-aim tunables (`TurretConfig::auto_aim`) live in `TurretConfig` (`crates/turret-core/src/config.rs`).

### Firmware structure

Hardware-independent logic is in `crates/turret-core` and unit-tested on the host: the SCS protocol, pulse/duty maths, battery maths, the command parser, the fire sequencer and the auto-aim control maths. The firmware runs one 5 ms control loop that owns all actuators. A console thread reads lines from USB-Serial-JTAG and the NimBLE host task decodes Command writes; both send commands over one channel. The ESP-NOW receive callback decodes messages from the vision node onto the same channel, and the startup log prints the turret's station MAC, which is the vision node's `TURRET_MAC`. `tracking.rs` runs [auto-aim](#assisted-manual-auto-aim) inside the loop. The loop publishes state snapshots and fire events to a `ble` thread, which rate-limits and notifies them, so no BLE call runs in the control loop. A BLE disconnect disarms and turns auto-aim off. The light gate ISR only stores timestamps in atomics.

The fire sequencer is a non-blocking state machine: spin up → push → retract → (next shot) → linear spin-down → cooldown. It refuses to fire while disarmed, busy, cooling down, or with zero speed. Bursts and auto fire are capped at `max_shots`. Disarm cuts the throttle and retracts the pusher immediately.

### Development console

Open with `espflash monitor` (or `cargo run`). Typed characters are echoed; Enter sends the line.

| Command | Effect |
|---|---|
| `help` | List commands |
| `arm` / `disarm` | Allow / stop flywheels and pusher (boots disarmed); `arm` needs the arm switch on and a battery that is not empty or faulty |
| `status` | Arming, fire phase, battery, last gimbal target, auto-aim (`off`, `on, following #id`, `on, waiting for #id` while the track is not in view, `on, no selection`) and the vision link (`up` when heard within 1.5 s) |
| `ping <id>` | Ping a serial bus servo |
| `setid <old> <new>` | Change a serial bus servo's ID (0–253): unlock its EEPROM, write the ID, lock it again under the new ID, then ping it. Disarmed only. Every servo on the bus with the old ID takes the new one, so connect only that servo |
| `regr <id> <addr> [len]` | Read 1–8 bytes of a servo's memory table and print them in decimal |
| `regw <id> <addr> <val>` | Write one byte of a servo's memory table, for trying settings such as the dead zones (26, 27) or minimum starting force (24–25, big-endian). Disarmed only. The EEPROM stays locked, so the change is lost at power-off; the ID (5) and the lock (48) are refused |
| `pusher <µs>` / `pusher off` | Hold the pusher at a pulse of 500–2500 µs to calibrate it, or release it to retracted. Disarmed only; `arm` and losing the BLE link release it. The servo only has power with the arm switch on |
| `P;pan;tilt;vpan;vtilt` | Move the gimbal, servo units; turns auto-aim off first |
| `F;1;mode;throttle;burst` | Fire; mode 0 single, 1 burst, 2 auto; throttle 0–100 % |
| `F;0` | Cease fire after the current shot |
| `B` | Battery voltage, percent and health |
| `unpair` | Forget all bonded phones |
| `auto on [id]` / `auto off` | Turn [auto-aim](#assisted-manual-auto-aim) on and follow vision track `id` (the `#id` that `boxes` prints on the vision console); without `id` it waits for a selection and never picks a person itself. `auto off` stops following and the gimbal holds where it is |
| `link` | When the vision node was last heard and how many `Targets` arrived in the last second: `vision heard N ms ago, M targets/s` |

### Vision node (`firmware/vision`)

A Freenove ESP32-S3 WROOM CAM (8 MB octal PSRAM, 8 MB flash) with a microSD card. Its camera is a GC0308, a VGA sensor without hardware JPEG; an OV2640 on the same connector works unchanged; pins and power are in [wiring.md](wiring.md#vision-node). Person detection (`espressif/pedestrian_detect`, Pico, about 125 ms a frame by Espressif's figure, not yet measured here), face detection (`espressif/human_face_detect`, MSR+MNP) and face features (`espressif/human_face_recognition`, MFN) are esp-dl components fetched by the ESP-IDF component manager. A small C++ shim (`firmware/vision/components/face`) gives them a C API that is bound into Rust. The models are compiled into flash, so detection does not need the card.

The node detects whole bodies; face recognition is parked. `main` builds the pipeline without the face models (`Vision::faces` is `None`). Three threads share the work, handing frames on through single "latest" slots and a pool of five frame buffers, so nothing queues:
- `camera` (core 0, priority 8) grabs every RGB565 QVGA frame and copies it into the detection slot, replacing any frame detection has not taken yet, so detection starts at once on the newest frame (at most one camera frame old). It also runs the [fast tracker](#fast-tracker) on every frame.
- `vision` (core 1) takes the frame from the slot → person detect on the raw pixels (`min_person_score`; esp-dl's boxes have inclusive corners, so the node adds one to the right and bottom edge) → IoU tracker (track ids 0–254; 255 is the BLE protocol's "none") → `Targets` to the turret over the [inter-node link](#inter-node-link) → while a phone is watching, hands the frame and its boxes to `encode`.
- `encode` (core 0, priority 4) encodes the latest handed-over frame as JPEG in software and publishes it to the stream, so the stream runs at the detection rate and the encode no longer delays detection.

`age_ms` in `Targets` is measured from the camera's frame-start timestamp. A `Heartbeat` goes to the turret every 500 ms, and the node records when it last heard the turret's. `status` on the vision console prints the camera and detection frame rates, the time detection waited for a frame and that frame's age, the time of each stage and when the turret was last heard; `boxes` prints each detected track as `#id cx,cy wxh`. The hardware-independent parts are in `crates/vision-core` and unit-tested on the host: tracker, gallery matching, identity policy, recognition schedule, enrollment rules, people file and stream codec. Thresholds are in `VisionConfig`.

Recognition (parked: the face path still builds, and the rules below still hold when `Vision::faces` is `Some`; while it is `None` people are not loaded and every enrollment fails with "recognition is off"):
- Every enrolled person is either *protected* or a *target*. Unknown faces are never engaged (see [Safety requirements](#safety-requirements)), so only people enrolled as targets can ever be engaged: being a target is opt-in.
- A face matches a person by cosine similarity of the L2-normalised features against each of the person's samples (`match_similarity`), with a clear margin over the next person (`match_margin`).
- A track becomes *target* only after `target_confirmations` agreeing recognitions of the same target person. One failed recheck drops it back to unknown. A track that ever matches a protected person, as best match or runner-up, stays protected until the track is lost.
- A face feature costs about 250 ms, so detection runs on every frame and recognition runs per track: new and unconfirmed tracks first, then confirmed targets every `recheck_ms`.
- Enrollment needs exactly one face in view and takes `enroll_samples` samples. It is refused when the face already matches someone, so a protected person cannot be enrolled again as a target under another name. An extra sample must match the person it is added to.
- People are stored on the card as `people.bin` (postcard with a format version and the feature length, so a model change is detected) plus one enrollment snapshot each in `people/<id>.jpg`. Without a card, detection and the stream still run, every face is unknown, and enrollment is off.

Camera choice:
- **Range is set by the lens and the models, not the sensor.** The face detector scales each frame down to 160×120, the person detector resizes it to its 224×224 input, and recognition works on 112×112 face crops, so QVGA is enough and a higher resolution buys little. With a lens of about 60° across, a 15 cm face is roughly 30 px wide at 1.5 m and 15 px at 3 m, so expect reliable detection and recognition to about 1.5–2.5 m. A narrower lens (40–50°) makes faces larger and extends that range, at the cost of a smaller view that the gimbal partly makes up for. A wide-angle lens shortens it.
- **GC0308 drawbacks** (the board's stock sensor): no hardware JPEG, so the S3 encodes every frame on the same core as detection and recognition; a noisier image with weaker colour and exposure in poor indoor light, which hurts both models; and fewer exposure and white-balance controls in esp32-camera. It is fine for bring-up.
- **Alternatives on the same 24-pin connector, all supported by esp32-camera:** the OV2640 has a much better image, hardware JPEG and many lens options, and is cheap and common. The OV3660 is better again in low light. The OV5640 has the best image and autofocus versions, but more power and heat, mostly wasted at QVGA.
- **Plan:** keep the GC0308 until the node works on hardware, then move to an OV2640 with a normal or narrow lens. With it, capture the sensor's hardware JPEG and decode it in software for detection, so the stream needs no encode. Choose the pipeline from the detected sensor in `camera.rs` and the face shim, rather than hard-coding one.

Network:
- WPA2 softAP `DART Vision` on a fixed channel 1, password compiled in from `VISION_WIFI_PASSWORD` (8–63 characters). The channel is fixed because ESP-NOW (step 4c) shares the radio. The password is the only access control for enrollment.
- `http://192.168.71.1/` serves the enrollment page: the live view with person or face boxes, enroll by name and role, add samples, remove people. While recognition is parked the page still shows the stream and enrolling reports "recognition is off".
- `ws://192.168.71.1/stream` carries the [vision stream](#vision-stream-protocol), at most 3 clients.
- JSON API used by the page: `GET /api/people`, `POST /api/people?name=…&role=target|protected`, `POST /api/people/{id}/samples`, `DELETE /api/people/{id}`, `GET /api/people/{id}/photo`, `GET /api/enrollment` (idle, running, done with the id, or failed with a reason). Enrollment runs on the vision thread; the page polls its status.
- The vision console is on UART0, the board's CH343 USB port, with the log mirrored to the native USB port. It has `help`, `status`, `boxes` and `people`, and the startup log prints the node's softAP MAC, which is the turret's `VISION_MAC`. A startup failure is logged and the node stops instead of rebooting in a loop, except the ESP-NOW link: when it fails to start the node logs it and runs without it, so detection and the stream still work.

#### Fast tracker

Detection runs at about 6 Hz and its results are about 125 ms old, so the camera thread follows the person auto-aim follows in every camera frame between detections (`vision_core::fast`, host-tested). The turret names that person with `Follow`; the vision node treats a `Follow` older than 1.5 s as none.

- It works on a half-resolution luma copy of each frame (160 × 120, each pixel the average of a 2 × 2 block).
- **Anchor.** On the first detection of the followed track it takes a template from that detection's frame: the torso part of the box (the middle half of the width, 0.25 to 0.6 of the height), never below the barrel line (`view_bottom_fraction`, 0.73 of the height, mirroring the turret's value), at most `fast_template_max_px` (16) half-resolution pixels a side. A box whose template would be under `fast_template_min_px` (6) on a side is not anchored; the turret then follows from detections only.
- **Track.** Each frame it predicts the template's position from its last step, searches `fast_search_px` (8, half resolution) around the prediction by sum of absolute differences, and moves the box (keeping the last detection's size). A match counts only if its mean difference per pixel is at most `fast_max_mad` (20) and it is clearly better (`fast_distinct_ratio`, 0.8) than the best match more than 3 px away, so a flat wall or a look-alike beside the person gives no update rather than a wrong one. After `fast_max_misses` (5) rejected frames in a row it drops the anchor and waits for the next detection.
- **Correction.** Each detection of the followed track is compared with the tracker's own box for that same frame. The tracker re-takes the template from the detected frame and moves its box `fast_box_follow` (0.3) of the way to the detected box, edge by edge, so the jumpy size and position of detection boxes reach the aim point smoothed; if they differ by more than `fast_max_correction` (1.0) box widths it drops the anchor instead, since it probably slipped onto someone else.
- Each accepted frame sends a `Targets` with only the followed person; detection `Targets` are sent as before, with one shared `seq`, but leave the followed person out while the tracker has sent them within the last 300 ms: their detection box is older and jumpier and would only trip the turret's jump check.
- **Lost detection track.** When the IoU tracker drops or renames the followed track, the tracker keeps following on its template and takes corrections from the detection that overlaps its box at that frame best (IoU at least `fast_adopt_iou`, 0.3), still sending the turret's selected id. It lets go when no detection has confirmed it for `fast_unconfirmed_ms` (1000).
- `status` shows `aim` (tracked updates per second), the time per match, `following #id` / `waiting for #id` / `off` and the last correction in pixels.
- The firmware builds `vision-core` at `opt-level = 3` in both profiles, and without debug assertions or overflow checks in the dev profile; the rest stays size-optimized. At the size setting one match took about 220 ms, and 54 ms with the checks on, which starved the stream on core 0 until the app switched auto-aim off. The search and template sizes keep a match to about 74 000 pixel differences.

### Inter-node link

ESP-NOW with `turret-proto` messages encoded by postcard. That needs no cable through the gimbal and has low latency without a router.

- Unicast on Wi-Fi channel 1, the same channel as the vision softAP. Each node registers the other as an encrypted peer by MAC, using `DART_LINK_KEY` (32 hex digits, the same on both nodes) as the local master key. The turret takes the vision node's MAC from `VISION_MAC` and the vision node takes the turret's from `TURRET_MAC` (`aa:bb:cc:dd:ee:ff`). All three are build-time variables parsed by `turret_proto::parse_key` and `parse_mac`, so a bad value fails the build.
- A message is at most `MAX_MESSAGE_SIZE` (250) bytes, one ESP-NOW frame.
- Messages: `Heartbeat { node, uptime_ms }`, and `Targets { seq, age_ms, width, height, people }` from the vision node: the tracked people in one frame of `width` x `height` pixels, at most `MAX_PEOPLE` (8), each with `track`, `score`, and a box `x`, `y`, `w`, `h`. After each detection it carries every tracked person; between detections the [fast tracker](#fast-tracker) sends one per camera frame with only the followed person. Both share one `seq`. `age_ms` is the time since the frame was captured. `Follow { track }` from the turret: the track auto-aim follows, none when auto-aim is off or has no selection, sent at once when it changes and repeated every 500 ms. It only tells the vision node whom to track quickly.
- Nothing received over the link can arm, fire or move the gimbal directly; the turret only uses `Targets` for auto-aim, and `Follow` only steers the vision node's tracking.

### Video stream to the phone

The phone app shows the camera view with a crosshair for manual targeting. Video does not go over BLE: Web Bluetooth moves roughly 20–100 KB/s, a QVGA JPEG is 8–15 KB, and the frames would compete with Aim and Fire writes. The video also originates on the vision node, which has no BLE link to the phone.

- BLE stays the only control channel. The video link is display-only and carries no commands.
- The phone joins the vision node's softAP and opens `ws://192.168.71.1/stream`. Each message is one [vision stream](#vision-stream-protocol) frame: a software-encoded JPEG plus the face boxes and classes from the same frame. Only frames that went through detection are sent, so the stream rate is the detection rate.
- The softAP and ESP-NOW share the radio and must use the same channel.
- **Mixed content** is handled with Chrome Local Network Access. The PWA is served over HTTPS and the camera over plain HTTP; the app opens the WebSocket with `{ targetAddressSpace: 'local' }` (Chrome 154+), and a private IP literal counts as local. Chrome asks once for the local network permission. This works on Android Chrome with mobile data on and BLE to the turret connected at the same time. Chrome then marks the page as not secure in the address bar, because it loads a plain `ws://` stream. If the stream ever fails to connect, check that the phone stayed on the AP; Android may offer to leave a network without internet. The fallback, if LNA ever stops working, is a `fetch()`-streamed multipart MJPEG, which LNA also allows.
- **Faces in manual aim.** The app draws each face box in its class colour and a torso hint below it (an arrow at the bottom edge when the torso is out of frame), but never blocks Fire: in manual mode the operator is responsible. Autonomous mode (step 5) places the aim point below the face on the controller.
- The overlay has a fixed crosshair at the image centre (camera boresight). The floating impact reticle, which shows where the next dart is expected to land, comes after step 3 (see [Sensor mounting and aim point](#sensor-mounting-and-aim-point-open)). Tap-to-aim would need a calibration from image coordinates to pan/tilt; that maths goes in `turret-core`.

## Sensor mounting and aim point (*open*)

The camera and the TFmini Plus are mounted on the tilt stage, so they move with the barrel, with their axes parallel to the barrel rather than converged on it.

```
        [ camera ]      directly above the barrel, h ≈ 3–5 cm
        [ TFmini ]      next to the camera
  ══════(  barrel  )══════►
```

- **Camera directly above the barrel.** With no lateral offset, parallax and drop are both vertical, so the impact point moves along one image column and the calibration has one dimension. Any remaining lateral error is a constant trim.
- **Parallel, not converged.** The camera-to-barrel offset `h` stays the same in metres at every range, so its angle is `atan(h / R)`. A converged mount is only right at one range.
- **Lidar next to the camera.** The range must come from what is under the crosshair. The TFmini Plus beam spreads a few degrees (check the datasheet), roughly 15–35 cm across at 5 m, so a small target at range partly returns the background. The app can draw the beam footprint so an unreliable reading is visible.
- **Mass and vibration.** Keep the sensors close to the tilt axis, and soft-mount the camera against flywheel vibration. The camera talks over ESP-NOW and only needs power through the gimbal; the lidar's UART runs through the gimbal to the controller.

The impact point in the image, with the camera's vertical focal length `fy` in pixels and the dart's drop `drop(R, v)` at range `R` and dart speed `v`:

```
pixel_y = cy + fy · (h + drop(R, v)) / R
```

With h = 4 cm and the stock OV2640 lens at QVGA (fy ≈ 250–300 px), parallax alone is about 10 px at 1 m and 2 px at 5 m.

- **Drop is measured, not modelled.** Drag, wobble and flywheel spin dominate foam-dart flight, and darts can rise at short range. Shoot groups at a board at about 1, 2, 3, 5 and 8 m and two or three throttles, record the mean impact in image pixels, and interpolate. Recording in pixels makes the focal length unnecessary.
- **Indexed by dart speed, not throttle.** ESC throttle is open loop and drifts with pack voltage. The table is indexed by light gate speed, and the next shot's speed is estimated from recent shots at the same throttle (or from throttle and pack voltage until there are any).
- **Spread.** The reticle is a circle that grows with range from the measured group size, not a point.

The table and the interpolation live in `turret-core` and are unit-tested on the host. The same function serves every mode:
- **Manual:** the app draws the floating reticle from the offset the controller reports.
- **Assisted manual:** the user, or auto-aim, holds the fixed crosshair on the target and the controller adds the tilt offset before firing.
- **Autonomous:** the controller adds the tilt offset so the impact point lands on the torso aim point.

The app needs the range and the reticle offset, so State gets new fields in protocol version 3: range in cm with a valid flag, and the reticle offset and radius computed on the controller, so the table lives in one place. Video arrives over Wi-Fi and range over BLE with different delays; that is acceptable for the overlay, but the no-fire-without-range rule always uses the controller's own fresh reading.

## Targeting loop

There are three modes. In **manual** mode the user aims with the joystick and fires. In **assisted manual** mode (auto-aim) the turret keeps the gimbal on a person the user selected, and the user still decides when to fire. **Autonomous** mode (roadmap step 5) chooses and engages targets itself.

### Assisted manual (auto-aim)

Turned on by the BLE Auto-aim command or the console's `auto on [id]`. The maths is `turret_core::auto_aim` (host-tested); `firmware/turret/src/tracking.rs` runs it in the 5 ms control loop.

1. While the vision link is up (any message within 1.5 s), the loop reads both servos' present position (SCS register 56, 2 bytes, untrimmed back to logical units) every 20 ms into a ring buffer of about a second, and clears it when the link goes down. The read runs at the start of a loop pass, before that pass's commands and moves, so it never meets their bus traffic. Each read is an 8-byte request and an 8-byte reply at 1 Mbaud (160 µs on the wire); the request's echo on the one-wire bus is skipped, and the read returns as soon as a whole reply is in, so with the servo's return delay and the UART driver's 10-symbol receive timeout it takes well under 1 ms, and a sample of both servos costs the loop under 2 ms every 20 ms. Only a servo that does not answer costs the 20 ms reply timeout: after three failed reads in a row it retries once a second, so a silent servo stalls the control loop for up to 20 ms on three passes and then at most once a second, armed or not.
2. Each `Targets` message's capture time is its arrival time minus `age_ms`. The camera is on the tilt stage, so pixel errors are relative to where the gimbal pointed then; the loop looks that position up in the buffer. When it has no sample within 50 ms the message still counts for the sequence and interval bookkeeping, but it is not measured.
3. The aim point is on the selected person's chest, on the box's vertical centre line `chest_fraction` (0.3) of the box height below its top, clear of the head. When the box reaches the bottom of the visible view (within `bottom_tolerance_px`, 6 px) the person is cut off, so it is `top + shoulder_ratio × width` (ratio 0.75) instead, never higher than 0.3 of the height and never below the box. The visible view ends at `view_bottom_fraction` (0.73) of the image height: below about row 175 of a QVGA frame the camera sees the barrel and the vision mount, so a person standing behind the barrel line is cut off there, not at the frame's edge. Re-measure it if the camera or the mount changes: tilt the gimbal down with a person in view and note the row where the bottom of their box stops moving.
4. Each frame turns the aim point into an absolute gimbal position, the position at capture plus the pixel error × units per pixel on each axis, which does not depend on how the gimbal has moved since. An alpha-beta filter (`filter_alpha` 0.6, `filter_beta` 0.25, a constant-velocity Kalman filter with fixed gains, scaled down in proportion for measurements less than `correction_period_ms` apart so the tracker's faster messages do not shake the gimbal more) keeps a position and velocity estimate on each axis from these measurements and their capture times, with the velocity capped at `max_speed`. The estimate starts afresh on a new selection, after a dropped one and after a gap longer than `lost_after_ms`. A capture older than the estimate (a detection arriving after the vision node's fresher fast-tracker updates) still counts for the sequence, for keeping the person in view and for the jump check, but does not change the estimate.
5. After every position sample (`follow_period_ms`, 20 ms) the loop moves the gimbal's goal toward the estimate extrapolated to the present: each axis gets the estimated velocity × one sample period as feedforward, plus a correction of `gain` × the goal's remaining error per `correction_period_ms` (170 ms, about one detection interval) when the present position is more than `dead_band_px` (in units per pixel) off. Steps build on the previous goal, kept as a fraction, not on the present position: under the barrel's weight the tilt servo stops about 3 units short of its goal and ignores goals closer than that, so steps from the present position never moved it. The goal starts at the present position after every new selection. The correction is capped at `max_step_fraction` (0.6) of the box width per `correction_period_ms`, a fixed period rather than the measured message interval, because the fast tracker's messages arrive much more often than detections, so the vision tracker (which matches boxes at an IoU of `track_iou`, 0.1) still matches the person in the next frame. The goal is clamped to the gimbal limits, and the speed covers the distance from the present position in one sample period, so a walking person is followed in one continuous sweep without lag instead of a step per frame. The extrapolation stops `max_predict_ms` (300 ms) after the last measured frame, so without new frames the gimbal comes to rest. When a person stops abruptly the gimbal runs on for about the link latency plus one frame (about 0.3 s of their motion) before it turns back.
6. The selection is dropped, with a Target lost event and `target lost: #id` in the log, when the selected track is missing for `lost_after_ms` (default 600 ms), when no `Targets` arrive for that long, or when the box jumps in size (`max_size_jump`) or position (`max_jump`) between two frames, the sign of the tracker handing the id to someone else. Other boxes near or overlapping the selected one do not drop it on their own: the tracker matches by overlap, so an id can only pass to another person through such a jump. The position check first takes out the gimbal's own motion between the two frames' capture positions, divided by units per pixel (+pan moves the scene left in the image, +tilt moves it up). Auto-aim stays on and the gimbal holds, so the user can select again.
7. A manual Aim (BLE or console `P;…`) and a BLE disconnect turn auto-aim off.

Tunables are in `TurretConfig::auto_aim`: `pan_units_per_px`, `tilt_units_per_px`, `gain`, `dead_band_px`, `lost_after_ms`, `max_size_jump`, `max_jump`, `max_step_fraction`, `min_speed`/`max_speed`, `filter_alpha`/`filter_beta`, `max_predict_ms`, `follow_period_ms`, `correction_period_ms`, the aim-point fractions, `bottom_tolerance_px` and `view_bottom_fraction`. The app's overlay mirrors the aim-point fields in `AIM_POINT_TUNING`.

**Calibrating units per pixel.** Measured on the turret on 2026-12-03 as about 1.04 (pan) and 1.06 (tilt); both are set to 1.05. To measure again:
1. Have a person stand still in view (`boxes` only lists person tracks), run `boxes` on the vision console, and note the centre x.
2. Pan by +50 with `P;…` and run `boxes` again. `pan_units_per_px` = 50 / |shift|, where shift is the change in centre x (+pan should move the person left, so centre x drops).
3. Repeat with tilt, using the centre y: `tilt_units_per_px` = 50 / |shift|.
4. Set both in `TurretConfig::default()`.
5. Check the signs: with auto-aim on and the person selected, a person right of centre must make pan increase and a person below centre must make tilt increase (run `status` on the turret console before and after). If an axis moves the wrong way, make its units per pixel negative; the jump check uses the same value, so it stays consistent.

If the gimbal shakes on a person standing still, lower `filter_alpha` and `filter_beta` or raise `dead_band_px`. If it lags behind a walking person, check `pan_units_per_px` first, since a wrong value makes the measured velocity wrong; then raise `filter_beta` so the velocity adapts faster, at the cost of more shake. If it runs on too far when a person stops, lower `max_predict_ms`. `gain` only sets how fast a remaining offset is pulled in.

### Autonomous (roadmap step 5)

1. The vision node reports a face box and its classification.
2. The aim point is placed **below** the face box (torso). The turret never aims at a face.
3. The pixel error from the image center drives the pan/tilt controller.
4. The TFmini Plus range and the expected dart speed give the elevation offset from the impact table (see [Sensor mounting and aim point](#sensor-mounting-and-aim-point-open)).
5. All safety gates pass → spin up flywheels → push one dart → measure speed → ramp down.

## Safety requirements

In every mode:
- A physical arm switch must be on to spin flywheels; BLE disarm and kill work at any time. The switch also cuts the pusher's power in hardware.
- Rate limit between shots, and a timeout that stops the flywheels.
- Firing logic never blocks the control loop (the original did).

In autonomous mode (roadmap step 5); in manual and assisted-manual mode the operator is responsible for what is fired at:
- No fire on uncertainty: unknown, low-confidence or authorized faces are never engaged.
- Torso aim offset; no fire when the aim point cannot be placed below the face.
- Minimum engagement range from the lidar; no fire without a valid range reading.

In assisted-manual mode (auto-aim):
- Auto-aim only moves the gimbal. It never arms, fires, or changes the fire sequencer. Firing is the existing Fire command from the user, unchanged.
- The aim point is on the chest, below the head. The turret never aims at a head.
- The turret stops following, holds its position and turns auto-aim's selection off when the selected person is lost, the ESP-NOW link goes stale, the BLE link drops, or any manual Aim command arrives. It never picks a new person by itself.
- The app turns auto-aim off when the page is hidden, as it already disarms.
- ESP-NOW messages carry boxes and heartbeats only; there is no message type that arms, fires or moves the gimbal directly.

## BLE protocol

The turret is a BLE peripheral for our own [phone app](#phone-app-app). This section is the contract between the two. The firmware side is `turret_core::remote` (codec, host-tested) and `firmware/turret/src/ble.rs` (NimBLE); the app side is `app/src/app/protocol/turret-protocol.ts`.

- Advertised name `DART Turret`. The 128-bit service UUID is not advertised (it does not fit next to the name), so Web Bluetooth filters on `namePrefix: "DART"` and lists the service in `optionalServices`.
- Service `8d6f0001-3b2a-4c1e-9f57-2e1d0c7a5b40`; the characteristics share the UUID with `0001` replaced.
- Every characteristic requires an authenticated link: LE Secure Connections with a static 6-digit passkey, compiled in from `TURRET_BLE_PASSKEY`. The first access triggers OS pairing; bonds are kept in NVS until `unpair` on the console.
- One connection at a time. Losing it disarms the turret.
- Little-endian, fixed layouts, every payload ≤ 20 bytes so the default ATT MTU suffices.

| Characteristic | UUID | Properties | Payload |
|---|---|---|---|
| Command | `8d6f0002-…` | Write with response | `op u8` + arguments |
| State | `8d6f0003-…` | Read, Notify | 14 bytes, below |
| Event | `8d6f0004-…` | Notify | `kind u8` + arguments |

Commands. A write that does not decode is answered with ATT error `0x80` (unknown op) or `0x81` (bad length or value); otherwise the outcome arrives as State and Event notifications.

| Op | Command | Arguments |
|---|---|---|
| `0x01` | Arm | – |
| `0x02` | Disarm | – |
| `0x03` | Aim | `pan u16, tilt u16, pan_speed u16, tilt_speed u16`, servo units, clamped to the gimbal limits |
| `0x04` | Fire | `mode u8` (0 single, 1 burst, 2 auto), `throttle u8` (0–100 %, 0 is rejected), `shots u8` (burst only, capped at `max_shots`) |
| `0x05` | Cease fire | – |
| `0x06` | Pusher calibration | `pulse_us u16`: 500–2500 holds the pusher at that pulse, 0 releases it to retracted. Ignored while armed; `arm` and losing the link release it |
| `0x07` | Auto-aim | `on u8` (0 off, 1 on), `track u8`: the track id to follow, `0xFF` for none (on with none waits for a selection; the turret never picks a person itself). Off with a track id is rejected with `0x81`. Auto-aim only moves the gimbal; it never arms or fires |

State, notified on change at most every 50 ms, once when notifications are turned on, and readable at any time:

| Byte | Field |
|---|---|
| 0 | Protocol version, currently 4; the app refuses versions it does not know |
| 1 | Flags: bit 0 armed, bit 1 fire sequencer idle and cooled down, bit 2 physical arm switch on, bit 3 vision node heard recently, bit 4 auto-aim on, bit 5 the selected person is in view |
| 2 | Fire phase: 0 idle, 1 spin-up, 2 pushing, 3 retracting, 4 spin-down |
| 3–4 | Battery pack mV, 0 until the first reading |
| 5 | Battery percent |
| 6–7, 8–9 | Last commanded pan, tilt; `0xFFFF` before the first move |
| 10–11 | Pulse the pusher is held at for calibration, µs; 0 when not held |
| 12 | Track id auto-aim follows, `0xFF` when none |
| 13 | Reserved, 0; ignored on decode |

Events, sent whatever started the action (console or app); a pending State change is flushed first so the two stay in order:

| Kind | Event | Arguments |
|---|---|---|
| `0x01` | Shot | `number u8, speed_kmh u16` (`0xFFFF` without a light gate reading) |
| `0x02` | Sequence finished | `shots u8` |
| `0x03` | Sequence aborted (disarm or link loss) | – |
| `0x04` | Fire rejected | `reason u8`: 0 disarmed, 1 busy, 2 cooling down, 3 no throttle |
| `0x05` | Gimbal move failed | – |
| `0x06` | Target lost (auto-aim dropped the selected person) | `track u8` |

## Vision stream protocol

The contract between the vision node and the phone app (and the enrollment page). After the WebSocket opens, the client sends one message of any content to subscribe: ESP-IDF 5.5 answers the handshake without calling the server's handler, so the node only learns about a client from its first message. The node then sends frames only while at least one client is subscribed. Each WebSocket binary message from the node is one frame, little-endian. The codec is `vision_core::stream` on the node and `app/src/app/protocol/vision-stream.ts` in the app, with the same byte vectors in both test suites.

| Byte | Field |
|---|---|
| 0 | Stream version, currently 2; the app refuses versions it does not know |
| 1 | Flags: bit 0 recognition on (card mounted and someone enrolled), bit 1 enrollment running |
| 2–3 | Frame sequence number, wrapping |
| 4–5, 6–7 | Image width, height in pixels |
| 8 | Box count `n`, at most 8 |
| 9 … | `n` boxes of 11 bytes: `track u8`, `kind u8` (0 unknown face, 1 protected face, 2 target face, 3 person), `confidence u8` (similarity in % for a face, 0 when unknown; detection score in % for a person), `x, y, w, h u16` in image pixels |
| 9 + 11·n … | The JPEG image |

## Phone app (`app/`)

Angular 22 PWA over Web Bluetooth, for Chromium on Android and desktop. It is served from GitHub Pages and can be installed to the home screen. It is zoneless and signal-based: Bluetooth notifications write straight into signals, and commands are only sent from user input.

| Path (`app/src/app/`) | Role |
|---|---|
| `protocol/turret-protocol.ts` | The [BLE protocol](#ble-protocol) codec, the TypeScript twin of `turret_core::remote`. Its tests use the same byte vectors as the Rust tests |
| `link/` | `TurretLink` interface and the Web Bluetooth implementation. `CommandQueue` keeps one write in flight: a newer Aim, Auto-aim or Pusher command replaces a queued one, Disarm drops everything queued except a queued Auto-aim off, which it sends after the disarm, and Cease fire jumps ahead of queued Fire |
| `turret/turret.ts` | Connection, state, event log and shots as signals; the only place commands are sent from |
| `aim/aim-controller.ts` | Rate-control joystick maths: deadzone, expo, integration, clamp to each axis's range, at most one Aim per 50 ms. While the stick is held, each Aim targets 150 ms ahead at the stick's rate (SC15 speed is about one position unit per second), so a late packet does not stop the servo; release sends the aim itself. Tunables are in `AIM_TUNING`; its pan and tilt ranges mirror the gimbal limits in `TurretConfig`, so keep them in step |
| `aim/auto-aim.ts` | The `AutoAim` service: available only with the turret connected, its vision link up and the video live and fresh. Toggles auto-aim (selecting the only visible person, otherwise on with no selection), selects a tapped person, offers a Follow button per person while on with more than one person in view, shows `Tap a person` and `Target lost` notices (only while on), and polls every 250 ms to send auto-aim off once when the video is lost or stale |
| `protocol/vision-stream.ts` | The [vision stream](#vision-stream-protocol) codec, the TypeScript twin of `vision_core::stream` |
| `vision/` | `VisionLink` (WebSocket with Local Network Access) and the `Vision` service: connection, latest frame, retry, camera address kept in localStorage. `overlay.ts` holds the torso hint geometry, `OVERLAY_TUNING`, the aim-point tuning `AIM_POINT_TUNING` (mirrors `TurretConfig::auto_aim`), and the tap-to-person helpers `toImagePoint` and `boxAt` |
| `ui/` | Connect screen, control panel, joystick, hold-to-arm switch, fire panel (Signal Forms), telemetry, pusher calibration (shown while disarmed and idle, without the camera), video view (camera canvas with crosshair, face boxes and torso hints, person boxes with a chest marker, tap on a person box to select it, the selected one drawn in the fire colour with a thicker outline; greyed out when a frame is over 500 ms old), auto-aim controls (the Auto-aim toggle, a keyboard-reachable `Follow #id` button per person while auto-aim is on and more than one person is in view, and the auto-aim notices). With the camera on, the page goes full screen in landscape and the video fills it, with the status line, arm switch, joystick, compact fire panel and the auto-aim controls (bottom centre, in their own grid area so nothing covers them) overlaid and the log hidden |

The app adds these safety behaviours on top of the firmware's rules, without replacing them:
- Arming needs a 1 s hold.
- Disarm is one tap and always visible while armed.
- The page disarms the turret when it is hidden, and releases a held pusher.
- Auto-aim turns off when the page is hidden (Auto-aim off is sent on every hide while connected, whatever the last State said), the video goes stale or the joystick is used.
- Auto fire only runs while the button is held.
- Fire is only enabled when the turret reports armed and ready.
- The app refuses a turret with an unknown protocol version.

Develop with `npm start` in `app/` and open `http://localhost:4200` in Windows Chrome; `localhost` counts as a secure context. To use a phone, forward port 4200 from `chrome://inspect`, or use the Pages build. `.github/workflows/app.yml` checks formatting, runs the tests, builds with the repository name as base href, and deploys `main` to Pages.

## Original firmware pin map (Arduino, ESP32-S3)

| GPIO | Use |
|---|---|
| 17, 18 | ESC 1, ESC 2 |
| 39 | Pusher servo |
| 33 / 34 | UART1 TX / RX to the SC15 bus |
| 16 | Light gate in code, battery divider in the wiring diagram (light gate is IO38 there) |
| 1, 2, 3, 5, 6, 10 | GC9107 LCD (RST, MOSI, SCK, CS, DC, backlight) on the LilyGO T-QT |

## Known defects in the original, not to be ported

- Hardware timer 0 is shared by the fire timeout and the servo pulse generator.
- The timer ISR prints to `Serial`.
- The ESC ramp-down subtracts 5 from an unsigned value and can wrap.
- Firing blocks the BLE loop for 1–2 s.
- Command strings are shared between the BLE callback and the loop without locking.
- The battery level is hard-coded to 50 %.

## Roadmap

1. Repository, toolchain and Claude Code setup, `turret-proto` heartbeat. *(done)*
2. a. Turret drivers (SC15 gimbal, ESCs, pusher, light gate, battery) and the fire sequencer, driven from the USB console. *(done, bench-tested without actuators)*
   b. BLE peripheral with our own protocol (see [BLE protocol](#ble-protocol)), passkey bonding, disarm on link loss. *(done, tested on hardware)*
   c. Angular PWA in `app/` over Web Bluetooth: pair, arm/disarm, joystick aim, fire modes, state and shot telemetry, installable. Runs in Chromium browsers on Android and desktop; iOS Safari has no Web Bluetooth. *(done, tested against a simulated GATT server; pairing and aim tuning still to be checked on the turret)*
3. TFmini Plus driver, the impact table indexed by range and dart speed, and range and reticle offset in State (protocol version 3).
4. a. Vision node: camera on the tilt stage, esp-dl face detection and recognition, enrollment from a web page on its softAP, people on the SD card. *(done, tested on the board with the GC0308)*
   b. Video stream to the phone app with the fixed crosshair, face boxes and torso hints (see [Video stream to the phone](#video-stream-to-the-phone)). *(done, tested on an Android phone)* After step 3: the floating impact reticle, and calibrating the impact table by shooting groups through the camera.
   c. Body tracking and auto-aim: person detection and tracking on the vision node, ESP-NOW link to the turret, assisted manual mode with tap to select in the app (BLE protocol version 4, stream version 2). *(done, tested in code; hardware checks pending)*
5. Autonomous engagement and its safety gates above.
