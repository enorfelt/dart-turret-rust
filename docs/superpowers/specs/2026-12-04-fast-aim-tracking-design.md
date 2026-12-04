# Fast aim tracking on the vision node

## Why

Auto-aim follows the selected person from `Targets` messages that arrive about every 170 ms and are about 100–125 ms old when they arrive, because the vision node runs person detection (~125 ms on the ESP32-S3) and the phone stream's software JPEG encode one after the other on one core. The turret now estimates the person's position and velocity (`turret_core::auto_aim`, commit e63d6cb) and follows smoothly, but in simulation a person who stops suddenly still makes the gimbal run on by about the link latency plus one frame, about 0.3 s of their motion, and lead for a moving shot (roadmap) needs fresh, frequent positions. A new camera does not help: detection, not the sensor, sets the rate. The user decided to keep the GC0308 for now and to improve the aim first, not the phone's video.

## What the user asked for (2026-12-04)

- Higher update rate and lower latency for the aim, with the current camera.
- Aim first; the phone video getting smoother is not a goal.
- Approach C on top of A (below): move the JPEG encode off the detection core and pipeline the camera, then add a fast tracker for the selected person between detections.

## Goals

- The turret receives the selected person's position at the camera's frame rate (measured, expected 12–15 Hz at today's 10 MHz camera clock), each about 20–40 ms old, instead of about 6 Hz at 100–125 ms.
- Detection itself runs at least as often as today, and while a phone is watching it is no longer slowed by the JPEG encode.
- The tracking logic is in `vision-core` and host-tested; the turret side changes only to tell the vision node who is selected and to accept measurements that arrive out of capture order.
- `status` on the vision console shows the new rates and times, so each step is measured on hardware.

Non-goals: a faster phone stream; fast updates for people who are not selected; a new camera or a higher camera clock (a later, separate experiment); changes to the phone app or the BLE protocol; scale or size estimation in the fast tracker; shot lead (roadmap step after this).

Anti-goals: the fast tracker silently moving onto another person (losing the person is acceptable, swapping is not); the turret moving when the selection is off or the link is down; anything new on the link that can arm, fire or move the gimbal directly; making detection noticeably slower: up to about 10 ms more per detection (PSRAM contention from the extra copy and the tracker on core 0) is accepted; beyond that, the detection hand-off uses a third camera frame buffer instead of a copy. *(Claude's call.)*

## Approaches

- **A. Pipeline only.** Move the JPEG encode and stream to core 0 and overlap the camera grab with detection. About 6 → 8 Hz while a phone watches, latency unchanged at ~125 ms. Small and low-risk.
- **B. Detect on both cores**, interleaving frames between two detector instances. About 12–15 Hz but every update still ~125 ms old; core 0 also carries Wi-Fi and the encode; unknown whether esp-dl runs two instances side by side.
- **C. Detect slowly, track the selected person quickly.** Detection stays on core 1; a light template tracker on core 0 follows the selected person in every camera frame and sends a `Targets` with just that person. Fastest and freshest updates; needs a turret → vision selection message; the template can slip, and detection corrects it.

**Chosen by the user: C on top of A.** A is needed anyway (the encode must leave core 1, and C needs the same camera hand-off). C is the only one that cuts latency, which is what drives the stop overshoot. B is the fallback if template tracking proves unreliable on hardware.

## Design

### Threads on the vision node

Today one `vision` thread on core 1 grabs, detects, sends `Targets` and encodes. It becomes three:

- **`camera` thread, core 0, high priority.** Owns `Camera`. Grabs every frame (`GRAB_LATEST`, two frame buffers, as today), makes a small greyscale copy for the fast tracker, runs the fast tracker when a selection is anchored (below), and sends its `Targets`. When the detection thread is idle it also copies the full RGB565 frame into the detection slot and wakes it. It returns the camera buffer as soon as both copies are done.
- **`vision` thread, core 1** (today's pipeline). Waits for a frame in the detection slot instead of grabbing one, then runs detection, the IoU tracker and the detection `Targets` exactly as today, and hands the frame plus its stream boxes to the encode thread. Enrollment and console requests stay here.
- **`encode` thread, core 0, lower priority than `camera`.** Only while a phone is watching: encodes the latest frame the vision thread handed over and publishes it to the stream, as `process` does today. If a newer frame arrives before it finishes, the older one is dropped. The stream therefore runs at the detection rate, as today.

Frame buffers live in PSRAM. The hand-offs are single "latest" slots (a mutex and a condition variable, or a FreeRTOS notification); nothing queues frames. Builder's call on the exact primitives and priorities, as long as the `camera` thread is never blocked by detection or encode.

### Selection message (`turret-proto`)

A new message, appended after the existing variants so their postcard tags do not change:

```
Message::Follow { track: Option<u8> }
```

sent by the turret to the vision node: the track auto-aim follows, `None` when auto-aim is off or has no selection. The turret sends it at once when the selection changes and repeats it with every heartbeat (500 ms), so a lost frame or a rebooted vision node recovers within half a second. The vision node treats a `Follow` older than 1.5 s (the existing link timeout) as `None`. A node built before this change fails to decode `Follow` and ignores it, which today's receive callbacks already do.

`Follow` only tells the vision node whom to track quickly. It cannot arm, fire or move the gimbal, so the inter-node rule "nothing received over the link can arm, fire or move the gimbal directly" holds; the architecture doc lists the new message.

On the turret, the control loop already knows the selection (`Tracking::status()`); the builder chooses how it reaches the heartbeat thread (an atomic is enough).

### Fast tracker (`vision_core`, host-tested)

A new module, for example `vision_core::follow`, working on small greyscale images so it is pure Rust and tested on the host with synthetic frames.

- **Image.** The camera thread converts each QVGA RGB565 frame to an 8-bit luma image at half resolution (160 × 120). Builder's call whether to subsample or average.
- **Anchor.** When the detection thread reports the selected track with a fresh detection, the tracker takes a template from that detection's frame: the torso part of the box (the middle half of the width, from about 0.25 to 0.6 of the height, so mostly chest and stomach, not head, not legs), at half resolution, capped to a size that keeps one match under about 5 ms. It remembers the box (position and size) and the frame's capture time.
- **Barrel line.** The template and the search window stay above `view_bottom_fraction` of the frame (about row 175 of 240), where the barrel and mount are; a box cut off there keeps the part above it. *(Claude's call.)*
- **Track.** For each new camera frame, it predicts the template's position from its last two positions (constant velocity), searches a window around the prediction (about ±12 px at half resolution, 24 px at full) by sum of absolute differences, and moves the box by the best match's offset. The box keeps the size of the last detection; there is no scale estimate.
- **Confidence.** A match is accepted only if its mean absolute difference per pixel is under a threshold and it is clearly better than the best match more than a few pixels away (so a repeated pattern or a second person does not win by a hair). On a rejected match the tracker sends nothing for that frame; after a few rejections in a row (about 0.3 s) it drops the anchor and waits for the next detection. Thresholds are `VisionConfig` fields, tuned on hardware.
- **Correction by detection.** Detection results describe a frame about 125 ms older than the tracker's current frame. The tracker keeps its own box for each recent frame (a short ring by capture time); when a detection of the selected track arrives, it compares the detected box with its own box for that same frame, shifts its current box by the difference, and re-takes the template from the detection's frame. If the difference is larger than about one box width, it drops the anchor instead, since it was probably following someone else.
- **Lifecycle.** The tracker runs only while `Follow` names a track and that track has been detected at least once since; it drops the anchor when `Follow` changes or goes `None`, when the IoU tracker drops the track, or on confidence loss as above.

### Messages from the vision node

The fast tracker sends an ordinary `Targets` for each accepted frame, with one person: the selected track's id, the score of its last detection, and the tracked box. `age_ms` is measured from that frame's capture time, as for detection. Detection `Targets` (every tracked person) are sent exactly as today. Both use the same `seq` counter, so the turret sees one increasing sequence.

`AutoAim::on_targets` already takes any `Targets` and measures the selected person against the gimbal position at capture, and its jump check and alpha-beta filter work at any rate. One change is needed:

- **Out-of-order captures.** A detection `Targets` describes a frame about 125 ms old, so it arrives after fast-tracker `Targets` for newer frames, with a higher `seq` but an older capture time. Today `measure` restarts the estimate (velocity 0) when a capture is older than the estimate. Instead, a capture older than the estimate is not measured: it still counts for `seq`, the interval average, `last_seen_ms`/in view and the jump check, but leaves the position and velocity estimate alone. While the fast tracker runs, the estimate is therefore fed by the tracker, and detection corrects the tracker on the vision node (below). Host-tested with interleaved fresh and stale messages. *(Claude's call: the alternatives were leaving the selected person out of detection `Targets`, which loses the turret's jump check as a backstop against a slipped tracker, or marking tracker messages in the protocol, which changes the message format for no gain.)*
- **Interval average.** The turret's detection-interval average (`interval_ms`) now tracks the faster message rate, which makes its correction step and the per-interval cap smaller per message but the same per second. No change needed; noted so it is not mistaken for a bug.

Two things to check on hardware rather than change up front:

- The jump check compares consecutive messages. A detection box that differs from the tracker's box by more than `max_jump` box widths drops the selection. That is the intended behaviour when the tracker slipped onto someone else, but if it fires on normal detection noise, the vision node's correction step (above) should be made tighter rather than the turret's check looser.
- `max_predict_ms` (300) and `lost_after_ms` (600) were chosen for ~6 Hz; they stay unless measurements show a reason.

### Console and stats

`status` on the vision console gains: camera frames per second, fast-tracker updates per second and time per match, anchor state (`following #id`, `waiting for #id`, `off`), and the last correction offset from detection in pixels. `status` on the turret already prints `Targets` per second. The existing per-stage times stay, with encode now reported from the encode thread.

## Rollout and measurement

Each step is built and host-tested by Claude, and stops for a hardware check before the next. Claude's builds use test secrets, so the user rebuilds and flashes each firmware from their own terminal; Claude then reads `status` over the consoles (COM4 turret, COM5 vision) while the user stands or walks in view, or the user pastes it. The first stop is measuring today's numbers with `status`, with and without a phone watching. *(Claude's call.)*

1. **Pipeline (A).** Camera, vision and encode threads. Measure: detection rate with a phone watching should match the rate without one; camera frame rate is now visible.
2. **`Follow` message.** Turret sends it, vision node logs and shows it in `status`. No behaviour change yet.
3. **Fast tracker.** Host-tested module first (synthetic moving patches, a second similar patch nearby, occlusion, detection corrections), then wired into the camera thread, together with the turret's out-of-order change. Measure on hardware: `Targets` per second on the turret, tracker time per match, correction offsets while a person walks, and whether the turret still drops the selection by its jump check.

**Done, or switch to B** (agreed with the user), measured while the user walks normally across the view with auto-aim on:

- the turret receives at least 10 `Targets` per second for the selected person (about 6 today);
- the turret drops the selection at most once per minute of normal walking, and never swaps to another person;
- the gimbal visibly overshoots less when the person stops, settling on them instead of swinging past.

If tuning the fast tracker cannot reach this, switch to approach B.

## Constraints

- ESP32-S3, 8 MB octal PSRAM; core 0 also runs Wi-Fi, ESP-NOW, the HTTP server and the console. The camera clock stays at 10 MHz (lowered for PSRAM contention); this design does not change it.
- Conventions from `CLAUDE.md`: hardware-independent logic in `crates/`, unit-tested; no code comments by default; `docs/architecture.md` updated with the threads, the `Follow` message, the new tunables and the new `status` fields.
- Safety requirements in `docs/architecture.md` are unchanged.

## Left to the builder

Thread priorities and stack sizes; the hand-off primitives; the greyscale conversion; template size, search radius and confidence thresholds within the bounds above (as `VisionConfig` fields); the ring length for correction; the module and type names; how the turret's heartbeat thread learns the selection.
