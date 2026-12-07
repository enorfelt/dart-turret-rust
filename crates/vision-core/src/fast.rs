use alloc::vec::Vec;
use heapless::Deque;

use crate::config::VisionConfig;
use crate::luma::Luma;
use crate::rect::Rect;

const HISTORY_LEN: usize = 16;
const DISTINCT_PX: i32 = 3;
const SAME_FRAME_US: i64 = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReportedTrack {
    pub id: u8,
    pub rect: Rect,
    pub detected: bool,
    pub score: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Off,
    Waiting,
    Anchored,
    Corrected { dx: i16, dy: i16 },
    Kept,
    Dropped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum State {
    #[default]
    Off,
    Waiting(u8),
    Following(u8),
}

#[derive(Debug, Clone)]
struct Anchor {
    track: u8,
    template: Vec<u8>,
    size: (u16, u16),
    position: (i32, i32),
    step: (i32, i32),
    step_us: i64,
    rect: Rect,
    captured_us: i64,
    confirmed_us: i64,
    misses: u8,
}

#[derive(Debug, Default)]
pub struct FastTracker {
    selected: Option<u8>,
    score: u8,
    anchor: Option<Anchor>,
    history: Deque<(i64, Rect), HISTORY_LEN>,
}

impl FastTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn select(&mut self, track: Option<u8>) {
        if track != self.selected {
            self.selected = track;
            self.unanchor();
        }
    }

    pub fn state(&self) -> State {
        match (&self.anchor, self.selected) {
            (Some(anchor), _) => State::Following(anchor.track),
            (None, Some(track)) => State::Waiting(track),
            (None, None) => State::Off,
        }
    }

    pub fn score(&self) -> u8 {
        self.score
    }

    pub fn on_detection(
        &mut self,
        tracks: &[ReportedTrack],
        frame: &Luma,
        captured_us: i64,
        config: &VisionConfig,
    ) -> Outcome {
        let Some(selected) = self.selected else {
            return Outcome::Off;
        };
        let at_frame = self
            .history
            .iter()
            .filter(|(t, _)| (t - captured_us).abs() <= SAME_FRAME_US)
            .min_by_key(|(t, _)| (t - captured_us).abs())
            .map(|&(_, rect)| rect);
        let reported = tracks
            .iter()
            .find(|track| track.id == selected && track.detected)
            .or_else(|| adopted(tracks, at_frame, config))
            .copied();
        let Some(reported) = reported else {
            return self.unconfirmed(captured_us, config);
        };
        self.score = reported.score;
        let (Some(anchor), Some(ours)) = (&self.anchor, at_frame) else {
            return if self.anchor(selected, reported.rect, frame, captured_us, config) {
                Outcome::Anchored
            } else {
                Outcome::Waiting
            };
        };
        let (dx, dy) = (
            centre(reported.rect).0 - centre(ours).0,
            centre(reported.rect).1 - centre(ours).1,
        );
        let limit = config.fast_max_correction * reported.rect.width() as f32;
        if ((dx * dx + dy * dy) as f32) > limit * limit {
            self.unanchor();
            return Outcome::Dropped;
        }
        let moved = (
            centre(anchor.rect).0 - centre(ours).0,
            centre(anchor.rect).1 - centre(ours).1,
        );
        let Some(applied) = self.retake(reported.rect, moved, frame, config) else {
            self.unanchor();
            return Outcome::Waiting;
        };
        if let Some(anchor) = self.anchor.as_mut() {
            anchor.confirmed_us = anchor.confirmed_us.max(captured_us);
        }
        for (at, rect) in self.history.iter_mut() {
            if *at >= captured_us - SAME_FRAME_US {
                *rect = shifted(*rect, applied.0, applied.1);
            }
        }
        Outcome::Corrected {
            dx: dx as i16,
            dy: dy as i16,
        }
    }

    fn unconfirmed(&mut self, captured_us: i64, config: &VisionConfig) -> Outcome {
        let Some(anchor) = &self.anchor else {
            return Outcome::Waiting;
        };
        if captured_us - anchor.confirmed_us > i64::from(config.fast_unconfirmed_ms) * 1000 {
            self.unanchor();
            return Outcome::Waiting;
        }
        Outcome::Kept
    }

    pub fn following(&self) -> Option<u8> {
        self.anchor.as_ref().map(|anchor| anchor.track)
    }

    pub fn anchor(
        &mut self,
        track: u8,
        rect: Rect,
        frame: &Luma,
        captured_us: i64,
        config: &VisionConfig,
    ) -> bool {
        self.anchor = None;
        self.history.clear();
        let Some((position, size)) = template_region(rect, frame, config) else {
            return false;
        };
        self.anchor = Some(Anchor {
            track,
            template: take_template(frame, position, size),
            size,
            position,
            step: (0, 0),
            step_us: 0,
            rect,
            captured_us,
            confirmed_us: captured_us,
            misses: 0,
        });
        self.remember(captured_us, rect);
        true
    }

    pub fn track(&mut self, frame: &Luma, captured_us: i64, config: &VisionConfig) -> Option<Rect> {
        let anchor = self.anchor.as_mut()?;
        let gap_us = captured_us - anchor.captured_us;
        let predicted = if anchor.step_us > 0 {
            (
                anchor.position.0 + scale(anchor.step.0, gap_us, anchor.step_us),
                anchor.position.1 + scale(anchor.step.1, gap_us, anchor.step_us),
            )
        } else {
            anchor.position
        };
        let Some(found) = search(frame, anchor, predicted, config) else {
            anchor.misses += 1;
            if anchor.misses >= config.fast_max_misses {
                self.anchor = None;
            }
            return None;
        };
        let step = (found.0 - anchor.position.0, found.1 - anchor.position.1);
        anchor.rect = shifted(anchor.rect, step.0 * 2, step.1 * 2);
        anchor.position = found;
        anchor.step = step;
        anchor.step_us = gap_us;
        anchor.captured_us = captured_us;
        anchor.misses = 0;
        let rect = anchor.rect;
        self.remember(captured_us, rect);
        Some(rect)
    }

    fn unanchor(&mut self) {
        self.anchor = None;
        self.history.clear();
    }

    fn retake(
        &mut self,
        detected: Rect,
        moved: (i32, i32),
        frame: &Luma,
        config: &VisionConfig,
    ) -> Option<(i32, i32)> {
        let anchor = self.anchor.as_mut()?;
        let (position, size) = template_region(detected, frame, config)?;
        anchor.template = take_template(frame, position, size);
        anchor.size = size;
        anchor.position = (
            (position.0 + moved.0 / 2).clamp(0, i32::from(frame.width - size.0)),
            (position.1 + moved.1 / 2).clamp(0, i32::from(frame.height - size.1)),
        );
        let before = centre(anchor.rect);
        anchor.rect = blend(
            anchor.rect,
            shifted(detected, moved.0, moved.1),
            config.fast_box_follow,
        );
        let after = centre(anchor.rect);
        Some((after.0 - before.0, after.1 - before.1))
    }

    fn remember(&mut self, captured_us: i64, rect: Rect) {
        if self.history.is_full() {
            self.history.pop_front();
        }
        let _ = self.history.push_back((captured_us, rect));
    }
}

fn take_template(frame: &Luma, position: (i32, i32), size: (u16, u16)) -> Vec<u8> {
    (0..i32::from(size.1))
        .flat_map(|y| (0..i32::from(size.0)).map(move |x| (x, y)))
        .map(|(x, y)| pixel(frame, position.0 + x, position.1 + y))
        .collect()
}

fn adopted<'a>(
    tracks: &'a [ReportedTrack],
    ours: Option<Rect>,
    config: &VisionConfig,
) -> Option<&'a ReportedTrack> {
    let ours = ours?;
    tracks
        .iter()
        .filter(|track| track.detected)
        .map(|track| (track, track.rect.iou(&ours)))
        .filter(|(_, iou)| *iou >= config.fast_adopt_iou)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(track, _)| track)
}

fn blend(from: Rect, to: Rect, fraction: f32) -> Rect {
    let mix = |a: i16, b: i16| {
        let moved = fraction * (f32::from(b) - f32::from(a));
        a + if moved >= 0.0 {
            (moved + 0.5) as i16
        } else {
            -((-moved + 0.5) as i16)
        }
    };
    Rect::new(
        mix(from.x0, to.x0),
        mix(from.y0, to.y0),
        mix(from.x1, to.x1),
        mix(from.y1, to.y1),
    )
}

fn centre(rect: Rect) -> (i32, i32) {
    (
        (i32::from(rect.x0) + i32::from(rect.x1)) / 2,
        (i32::from(rect.y0) + i32::from(rect.y1)) / 2,
    )
}

fn scale(step: i32, gap_us: i64, step_us: i64) -> i32 {
    (i64::from(step) * gap_us / step_us) as i32
}

fn shifted(rect: Rect, dx: i32, dy: i32) -> Rect {
    let add = |value: i16, delta: i32| (i32::from(value) + delta).clamp(-32_768, 32_767) as i16;
    Rect::new(
        add(rect.x0, dx),
        add(rect.y0, dy),
        add(rect.x1, dx),
        add(rect.y1, dy),
    )
}

fn pixel(frame: &Luma, x: i32, y: i32) -> u8 {
    frame.pixels[y as usize * usize::from(frame.width) + x as usize]
}

fn template_region(
    rect: Rect,
    frame: &Luma,
    config: &VisionConfig,
) -> Option<((i32, i32), (u16, u16))> {
    let (w, h) = (rect.width(), rect.height());
    let (full_w, full_h) = (i32::from(frame.width) * 2, i32::from(frame.height) * 2);
    let bottom = (config.view_bottom_fraction * full_h as f32) as i32;
    let x_start = (i32::from(rect.x0) + w / 4).max(0);
    let x_end = (i32::from(rect.x1) - w / 4).min(full_w);
    let y_start = (i32::from(rect.y0) + h * 25 / 100).max(0);
    let y_end = (i32::from(rect.y0) + h * 60 / 100).min(bottom).min(full_h);
    let (mut x, mut y) = (x_start / 2, y_start / 2);
    let (mut tw, mut th) = (x_end / 2 - x, y_end / 2 - y);
    let max = i32::from(config.fast_template_max_px);
    if tw > max {
        x += (tw - max) / 2;
        tw = max;
    }
    if th > max {
        y += (th - max) / 2;
        th = max;
    }
    let min = i32::from(config.fast_template_min_px);
    if tw < min || th < min {
        return None;
    }
    Some(((x, y), (tw as u16, th as u16)))
}

fn sad(frame: &Luma, anchor: &Anchor, x: i32, y: i32) -> u32 {
    let (tw, th) = (usize::from(anchor.size.0), usize::from(anchor.size.1));
    let width = usize::from(frame.width);
    let mut sum = 0u32;
    for row in 0..th {
        let start = (y as usize + row) * width + x as usize;
        let image = &frame.pixels[start..start + tw];
        let template = &anchor.template[row * tw..(row + 1) * tw];
        sum += image
            .iter()
            .zip(template)
            .map(|(&a, &b)| u32::from(a.abs_diff(b)))
            .sum::<u32>();
    }
    sum
}

fn search(
    frame: &Luma,
    anchor: &Anchor,
    predicted: (i32, i32),
    config: &VisionConfig,
) -> Option<(i32, i32)> {
    let max_x = i32::from(frame.width) - i32::from(anchor.size.0);
    let max_y = i32::from(frame.height) - i32::from(anchor.size.1);
    let radius = i32::from(config.fast_search_px);
    let mut scores = Vec::new();
    for y in (predicted.1 - radius).max(0)..=(predicted.1 + radius).min(max_y) {
        for x in (predicted.0 - radius).max(0)..=(predicted.0 + radius).min(max_x) {
            scores.push((sad(frame, anchor, x, y), (x, y)));
        }
    }
    let &(best, at) = scores.iter().min_by_key(|(score, _)| *score)?;
    let second = scores
        .iter()
        .filter(|(_, (x, y))| (x - at.0).abs() > DISTINCT_PX || (y - at.1).abs() > DISTINCT_PX)
        .map(|(score, _)| *score)
        .min()?;
    let area = u32::from(anchor.size.0) * u32::from(anchor.size.1);
    let close_enough = best <= u32::from(config.fast_max_mad) * area;
    let distinct = (best as f32) < config.fast_distinct_ratio * second as f32;
    (close_enough && distinct).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    const PATCH: i32 = 12;
    const FRAME_US: i64 = 33_000;

    fn config() -> VisionConfig {
        VisionConfig::DEFAULT
    }

    fn full_correction() -> VisionConfig {
        VisionConfig {
            fast_box_follow: 1.0,
            ..config()
        }
    }

    fn texture(seed: u32, x: i32, y: i32) -> u8 {
        let mut n = seed
            .wrapping_mul(747_796_405)
            .wrapping_add((x as u32).wrapping_mul(2_891_336_453))
            .wrapping_add((y as u32).wrapping_mul(1_181_783_497));
        n ^= n >> 15;
        n = n.wrapping_mul(2_246_822_519);
        n ^= n >> 13;
        (40 + n % 181) as u8
    }

    fn scene(width: u16, height: u16, background: u8, patches: &[(i32, i32, u32)]) -> Luma {
        let mut pixels = vec![background; usize::from(width) * usize::from(height)];
        for &(px, py, seed) in patches {
            for y in py.max(0)..(py + PATCH).min(i32::from(height)) {
                for x in px.max(0)..(px + PATCH).min(i32::from(width)) {
                    pixels[y as usize * usize::from(width) + x as usize] =
                        texture(seed, x - px, y - py);
                }
            }
        }
        Luma {
            width,
            height,
            pixels,
        }
    }

    fn person_box_around(px: i32, py: i32) -> Rect {
        let (x0, y0) = (2 * px - 12, 2 * py - 17);
        Rect::new(x0 as i16, y0 as i16, (x0 + 48) as i16, (y0 + 69) as i16)
    }

    fn anchored_at(px: i32, py: i32, patches: &[(i32, i32, u32)]) -> FastTracker {
        let mut tracker = FastTracker::new();
        let frame = scene(160, 120, 128, patches);
        assert!(tracker.anchor(3, person_box_around(px, py), &frame, 0, &config()));
        tracker
    }

    #[test]
    fn follows_a_textured_patch_moving_right() {
        let mut tracker = anchored_at(40, 50, &[(40, 50, 1)]);
        let start = person_box_around(40, 50);
        for i in 1..=8 {
            let frame = scene(160, 120, 128, &[(40 + 3 * i, 50, 1)]);
            let rect = tracker
                .track(&frame, i64::from(i) * FRAME_US, &config())
                .unwrap_or_else(|| panic!("lost at frame {i}"));
            let expected = i32::from(start.x0) + 6 * i;
            assert!(
                (i32::from(rect.x0) - expected).abs() <= 2,
                "frame {i}: {rect:?}"
            );
            assert_eq!(rect.y0, start.y0);
        }
        assert_eq!(tracker.following(), Some(3));
    }

    #[test]
    fn rejects_a_flat_wall() {
        let mut tracker = anchored_at(40, 50, &[]);
        let frame = scene(160, 120, 128, &[]);
        for i in 1..=i64::from(config().fast_max_misses) {
            assert_eq!(tracker.track(&frame, i * FRAME_US, &config()), None);
        }
        assert_eq!(tracker.following(), None);
    }

    #[test]
    fn identical_copy_nearby_is_not_followed() {
        let mut tracker = anchored_at(40, 50, &[(40, 50, 1)]);
        let frame = scene(160, 120, 128, &[(40, 50, 1), (40 + PATCH, 50, 1)]);
        let reaching = VisionConfig {
            fast_search_px: PATCH as u16,
            ..config()
        };
        assert_eq!(tracker.track(&frame, FRAME_US, &reaching), None);
    }

    #[test]
    fn different_patch_nearby_does_not_steal_the_track() {
        let mut tracker = anchored_at(40, 50, &[(40, 50, 1)]);
        let start = person_box_around(40, 50);
        let frame = scene(160, 120, 128, &[(40, 50, 1), (40 + PATCH, 50, 2)]);
        let rect = tracker.track(&frame, FRAME_US, &config()).unwrap();
        assert!((rect.x0 - start.x0).abs() <= 2, "{rect:?}");
    }

    #[test]
    fn occlusion_unanchors_after_misses() {
        let mut tracker = anchored_at(40, 50, &[(40, 50, 1)]);
        let frame = scene(160, 120, 128, &[]);
        for i in 1..=i64::from(config().fast_max_misses) {
            assert_eq!(tracker.track(&frame, i * FRAME_US, &config()), None);
        }
        assert_eq!(tracker.following(), None);
    }

    #[test]
    fn tiny_box_does_not_anchor() {
        let mut tracker = FastTracker::new();
        let frame = scene(160, 120, 128, &[(40, 50, 1)]);
        assert!(!tracker.anchor(3, Rect::new(80, 100, 96, 130), &frame, 0, &config()));
        assert_eq!(tracker.following(), None);
    }

    #[test]
    fn patch_leaving_the_frame_stops_without_panicking() {
        let mut tracker = anchored_at(120, 50, &[(120, 50, 1)]);
        for i in 1..=30 {
            let frame = scene(160, 120, 128, &[(120 + 6 * i, 50, 1)]);
            tracker.track(&frame, i64::from(i) * FRAME_US, &config());
        }
        assert_eq!(tracker.following(), None);
    }

    #[test]
    fn template_stays_above_the_barrel_line() {
        let mut tracker = FastTracker::new();
        let frame = scene(
            160,
            120,
            128,
            &[(40, 50, 1), (40, 62, 2), (40, 74, 3), (40, 86, 4)],
        );
        assert!(tracker.anchor(3, Rect::new(68, 100, 116, 239), &frame, 0, &config()));
        let anchor = tracker.anchor.as_ref().unwrap();
        let bottom_full = (anchor.position.1 + i32::from(anchor.size.1)) * 2;
        assert!(bottom_full <= 176, "template reaches row {bottom_full}");
    }

    fn report(id: u8, rect: Rect, detected: bool) -> ReportedTrack {
        ReportedTrack {
            id,
            rect,
            detected,
            score: 77,
        }
    }

    fn walking(frames: i32) -> (FastTracker, alloc::vec::Vec<Luma>) {
        let mut tracker = FastTracker::new();
        tracker.select(Some(3));
        let mut scenes = vec![scene(160, 120, 128, &[(40, 50, 1)])];
        let outcome = tracker.on_detection(
            &[report(3, person_box_around(40, 50), true)],
            &scenes[0],
            0,
            &config(),
        );
        assert_eq!(outcome, Outcome::Anchored);
        for i in 1..=frames {
            scenes.push(scene(160, 120, 128, &[(40 + 3 * i, 50, 1)]));
            tracker
                .track(&scenes[i as usize], i64::from(i) * FRAME_US, &config())
                .unwrap();
        }
        (tracker, scenes)
    }

    #[test]
    fn off_without_a_selection() {
        let mut tracker = FastTracker::new();
        let frame = scene(160, 120, 128, &[(40, 50, 1)]);
        let outcome = tracker.on_detection(
            &[report(3, person_box_around(40, 50), true)],
            &frame,
            0,
            &config(),
        );
        assert_eq!(outcome, Outcome::Off);
        assert_eq!(tracker.state(), State::Off);
    }

    #[test]
    fn waits_until_the_selected_track_is_detected() {
        let mut tracker = FastTracker::new();
        tracker.select(Some(3));
        let frame = scene(160, 120, 128, &[(40, 50, 1)]);
        let outcome = tracker.on_detection(
            &[report(2, person_box_around(40, 50), true)],
            &frame,
            0,
            &config(),
        );
        assert_eq!(outcome, Outcome::Waiting);
        assert_eq!(tracker.track(&frame, FRAME_US, &config()), None);
    }

    #[test]
    fn anchors_on_first_detection_of_the_selection() {
        let (tracker, _) = walking(0);
        assert_eq!(tracker.state(), State::Following(3));
        assert_eq!(tracker.score(), 77);
    }

    #[test]
    fn missed_detection_keeps_following() {
        let (mut tracker, scenes) = walking(2);
        let outcome = tracker.on_detection(
            &[report(3, person_box_around(40, 50), false)],
            &scenes[2],
            2 * FRAME_US,
            &config(),
        );
        assert_eq!(outcome, Outcome::Kept);
        let frame = scene(160, 120, 128, &[(49, 50, 1)]);
        assert!(tracker.track(&frame, 3 * FRAME_US, &config()).is_some());
    }

    #[test]
    fn detection_corrects_drift_at_its_own_frame() {
        let (mut tracker, scenes) = walking(4);
        let (mut twin, _) = walking(4);
        let at_t2 = tracker
            .history
            .iter()
            .find(|(t, _)| *t == 2 * FRAME_US)
            .unwrap()
            .1;
        let outcome = tracker.on_detection(
            &[report(3, shifted(at_t2, 4, 0), true)],
            &scenes[2],
            2 * FRAME_US,
            &full_correction(),
        );
        assert_eq!(outcome, Outcome::Corrected { dx: 4, dy: 0 });
        let frame = scene(160, 120, 128, &[(55, 50, 1)]);
        let corrected = tracker.track(&frame, 5 * FRAME_US, &config()).unwrap();
        let plain = twin.track(&frame, 5 * FRAME_US, &config()).unwrap();
        assert!(
            (corrected.x0 - plain.x0 - 4).abs() <= 1,
            "{corrected:?} vs {plain:?}"
        );
    }

    #[test]
    fn correction_moves_the_box_part_of_the_way_to_the_detection() {
        let (mut tracker, scenes) = walking(4);
        let before = tracker.anchor.as_ref().unwrap().rect;
        let at_t2 = tracker
            .history
            .iter()
            .find(|(t, _)| *t == 2 * FRAME_US)
            .unwrap()
            .1;
        let detected = Rect::new(at_t2.x0 + 10, at_t2.y0, at_t2.x1 + 10, at_t2.y1 + 20);
        let half = VisionConfig {
            fast_box_follow: 0.5,
            ..config()
        };
        tracker.on_detection(
            &[report(3, detected, true)],
            &scenes[2],
            2 * FRAME_US,
            &half,
        );
        let after = tracker.anchor.as_ref().unwrap().rect;
        assert_eq!(after.x0 - before.x0, 5, "{before:?} -> {after:?}");
        assert_eq!(
            after.height() - before.height(),
            10,
            "{before:?} -> {after:?}"
        );
    }

    #[test]
    fn second_detection_does_not_apply_the_same_correction_twice() {
        let (mut tracker, scenes) = walking(4);
        let ring = |tracker: &FastTracker, t: i64| {
            tracker.history.iter().find(|(at, _)| *at == t).unwrap().1
        };
        let (at_t2, at_t3) = (ring(&tracker, 2 * FRAME_US), ring(&tracker, 3 * FRAME_US));
        tracker.on_detection(
            &[report(3, shifted(at_t2, 4, 0), true)],
            &scenes[2],
            2 * FRAME_US,
            &full_correction(),
        );
        let outcome = tracker.on_detection(
            &[report(3, shifted(at_t3, 4, 0), true)],
            &scenes[3],
            3 * FRAME_US,
            &full_correction(),
        );
        assert_eq!(outcome, Outcome::Corrected { dx: 0, dy: 0 });
    }

    #[test]
    fn large_disagreement_drops_the_anchor() {
        let (mut tracker, scenes) = walking(4);
        let far = shifted(person_box_around(46, 50), 60, 0);
        let outcome =
            tracker.on_detection(&[report(3, far, true)], &scenes[2], 2 * FRAME_US, &config());
        assert_eq!(outcome, Outcome::Dropped);
        assert_eq!(tracker.state(), State::Waiting(3));
    }

    #[test]
    fn detection_older_than_the_history_reanchors() {
        let (mut tracker, scenes) = walking(2);
        let detected = person_box_around(40, 50);
        let outcome = tracker.on_detection(
            &[report(3, detected, true)],
            &scenes[0],
            -100_000,
            &config(),
        );
        assert_eq!(outcome, Outcome::Anchored);
        assert_eq!(tracker.anchor.as_ref().unwrap().rect, detected);
    }

    #[test]
    fn track_dropped_by_the_iou_tracker_keeps_following_for_a_while() {
        let (mut tracker, scenes) = walking(2);
        let outcome = tracker.on_detection(&[], &scenes[2], 2 * FRAME_US, &config());
        assert_eq!(outcome, Outcome::Kept);
        assert_eq!(tracker.following(), Some(3));
    }

    #[test]
    fn unconfirmed_for_too_long_drops_the_anchor() {
        let (mut tracker, scenes) = walking(2);
        let late = i64::from(config().fast_unconfirmed_ms) * 1000 + 1;
        let outcome = tracker.on_detection(&[], &scenes[2], late, &config());
        assert_eq!(outcome, Outcome::Waiting);
        assert_eq!(tracker.following(), None);
    }

    #[test]
    fn renamed_track_on_the_box_corrects_it() {
        let (mut tracker, scenes) = walking(4);
        let at_t2 = tracker
            .history
            .iter()
            .find(|(t, _)| *t == 2 * FRAME_US)
            .unwrap()
            .1;
        let outcome = tracker.on_detection(
            &[report(9, shifted(at_t2, 4, 0), true)],
            &scenes[2],
            2 * FRAME_US,
            &full_correction(),
        );
        assert_eq!(outcome, Outcome::Corrected { dx: 4, dy: 0 });
        assert_eq!(tracker.following(), Some(3));
    }

    #[test]
    fn other_track_away_from_the_box_is_not_adopted() {
        let (mut tracker, scenes) = walking(4);
        let before = tracker.anchor.as_ref().unwrap().rect;
        let elsewhere = shifted(person_box_around(46, 50), 120, 0);
        let outcome = tracker.on_detection(
            &[report(9, elsewhere, true)],
            &scenes[2],
            2 * FRAME_US,
            &config(),
        );
        assert_eq!(outcome, Outcome::Kept);
        assert_eq!(tracker.anchor.as_ref().unwrap().rect, before);
    }

    #[test]
    fn changing_the_selection_drops_the_anchor() {
        let (mut tracker, _) = walking(1);
        tracker.select(Some(4));
        assert_eq!(tracker.state(), State::Waiting(4));
        tracker.select(None);
        assert_eq!(tracker.state(), State::Off);
    }

    #[test]
    fn fresh_tracker_waits_for_a_detection_after_select() {
        let mut tracker = FastTracker::new();
        tracker.select(Some(3));
        let frame = scene(160, 120, 128, &[(40, 50, 1)]);
        assert_eq!(tracker.track(&frame, FRAME_US, &config()), None);
        assert_eq!(tracker.state(), State::Waiting(3));
    }
}
