use crate::config::GimbalConfig;
use turret_proto::{Person, Targets};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutoAimConfig {
    pub pan_units_per_px: f32,
    pub tilt_units_per_px: f32,
    pub gain: f32,
    pub dead_band_px: u16,
    pub lost_after_ms: u64,
    pub max_size_jump: f32,
    pub max_jump: f32,
    pub max_step_fraction: f32,
    pub min_speed: u16,
    pub max_speed: u16,
    pub chest_fraction: f32,
    pub shoulder_ratio: f32,
    pub bottom_tolerance_px: u16,
    pub view_bottom_fraction: f32,
    pub correction_period_ms: u32,
    pub filter_alpha: f32,
    pub filter_beta: f32,
    pub max_predict_ms: u64,
    pub follow_period_ms: u32,
}

impl AutoAimConfig {
    pub const DEFAULT: Self = Self {
        pan_units_per_px: 1.05,
        tilt_units_per_px: 1.05,
        gain: 0.8,
        dead_band_px: 4,
        lost_after_ms: 600,
        max_size_jump: 0.4,
        max_jump: 1.0,
        max_step_fraction: 0.6,
        min_speed: 20,
        max_speed: 1000,
        chest_fraction: 0.3,
        shoulder_ratio: 0.75,
        bottom_tolerance_px: 6,
        view_bottom_fraction: 0.73,
        correction_period_ms: 170,
        filter_alpha: 0.6,
        filter_beta: 0.25,
        max_predict_ms: 300,
        follow_period_ms: 20,
    };
}

impl Default for AutoAimConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

const HISTORY_LEN: usize = 64;
const HISTORY_TOLERANCE_MS: u64 = 50;

fn round(value: f32) -> i32 {
    if value >= 0.0 {
        (value + 0.5) as i32
    } else {
        -((-value + 0.5) as i32)
    }
}

fn half_pixel(value: f32) -> f32 {
    round(value * 2.0) as f32 / 2.0
}

fn abs(value: f32) -> f32 {
    if value < 0.0 {
        -value
    } else {
        value
    }
}

// Snapped to half pixels so f32 noise (0.3 * 200 = 60.000004) does not leak into callers.
pub fn aim_point(person: &Person, _width: u16, height: u16, config: &AutoAimConfig) -> (f32, f32) {
    let top = f32::from(person.y);
    let bottom = top + f32::from(person.h);
    let x = f32::from(person.x) + f32::from(person.w) / 2.0;
    let chest = top + config.chest_fraction * f32::from(person.h);
    let visible_bottom = config.view_bottom_fraction * f32::from(height);
    let touches_bottom = bottom + f32::from(config.bottom_tolerance_px) >= visible_bottom;
    let y = if touches_bottom {
        let shoulders = top + config.shoulder_ratio * f32::from(person.w);
        shoulders.min(bottom).max(chest)
    } else {
        chest
    };
    (half_pixel(x), half_pixel(y))
}

#[derive(Debug, Clone)]
pub struct PositionHistory {
    samples: [(u64, (u16, u16)); HISTORY_LEN],
    next: usize,
    len: usize,
}

impl PositionHistory {
    pub const fn new() -> Self {
        Self {
            samples: [(0, (0, 0)); HISTORY_LEN],
            next: 0,
            len: 0,
        }
    }

    pub fn push(&mut self, at_ms: u64, position: (u16, u16)) {
        self.samples[self.next] = (at_ms, position);
        self.next = (self.next + 1) % HISTORY_LEN;
        self.len = (self.len + 1).min(HISTORY_LEN);
    }

    pub fn at(&self, at_ms: u64) -> Option<(u16, u16)> {
        self.samples[..self.len]
            .iter()
            .map(|&(t, position)| (t.abs_diff(at_ms), position))
            .filter(|&(distance, _)| distance <= HISTORY_TOLERANCE_MS)
            .min_by_key(|&(distance, _)| distance)
            .map(|(_, position)| position)
    }

    pub fn clear(&mut self) {
        self.next = 0;
        self.len = 0;
    }
}

impl Default for PositionHistory {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Move {
    pub pan: u16,
    pub tilt: u16,
    pub pan_speed: u16,
    pub tilt_speed: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoAimStatus {
    pub on: bool,
    pub selected: Option<u8>,
    pub in_view: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct AxisEstimate {
    position: f32,
    velocity: f32,
}

impl AxisEstimate {
    fn new(position: f32) -> Self {
        Self {
            position,
            velocity: 0.0,
        }
    }

    fn at(&self, seconds: f32) -> f32 {
        self.position + self.velocity * seconds
    }

    fn update(&mut self, measured: f32, seconds: f32, config: &AutoAimConfig) {
        let predicted = self.at(seconds);
        let residual = measured - predicted;
        // The gains are tuned for one measurement per correction period; more frequent ones each count for less.
        let weight = (seconds * 1000.0 / config.correction_period_ms.max(1) as f32).min(1.0);
        self.position = predicted + config.filter_alpha * weight * residual;
        if seconds > 0.0 {
            let max = f32::from(config.max_speed);
            self.velocity =
                (self.velocity + config.filter_beta * weight * residual / seconds).clamp(-max, max);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Estimate {
    pan: AxisEstimate,
    tilt: AxisEstimate,
    captured_ms: u64,
    width_px: f32,
}

struct Timing {
    seconds: f32,
    predicting: bool,
    period_ms: u32,
    share: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct AutoAim {
    config: AutoAimConfig,
    on: bool,
    selected: Option<u8>,
    last_box: Option<(Person, (u16, u16))>,
    estimate: Option<Estimate>,
    goal: Option<(f32, f32)>,
    last_seen_ms: u64,
    last_seq: Option<u16>,
    last_message_ms: Option<u64>,
    in_view: bool,
}

impl AutoAim {
    pub fn new(config: AutoAimConfig) -> Self {
        Self {
            config,
            on: false,
            selected: None,
            last_box: None,
            estimate: None,
            goal: None,
            last_seen_ms: 0,
            last_seq: None,
            last_message_ms: None,
            in_view: false,
        }
    }

    pub fn set(&mut self, on: bool, track: Option<u8>, now_ms: u64) {
        if !on {
            self.turn_off();
            return;
        }
        self.on = true;
        self.drop_selection();
        self.selected = track;
        self.last_seen_ms = now_ms;
    }

    pub fn turn_off(&mut self) {
        self.on = false;
        self.drop_selection();
    }

    pub fn last_box(&self) -> Option<Person> {
        self.last_box.map(|(person, _)| person)
    }

    pub fn status(&self) -> AutoAimStatus {
        AutoAimStatus {
            on: self.on,
            selected: self.selected,
            in_view: self.on && self.selected.is_some() && self.in_view,
        }
    }

    pub fn on_targets(
        &mut self,
        targets: &Targets,
        at_capture: Option<(u16, u16)>,
        now_ms: u64,
    ) -> Option<u8> {
        let link_restarted = self
            .last_message_ms
            .is_some_and(|last| now_ms.saturating_sub(last) > self.config.lost_after_ms);
        if let Some(last) = self.last_seq.filter(|_| !link_restarted) {
            if (targets.seq.wrapping_sub(last) as i16) <= 0 {
                return None;
            }
        }
        self.last_seq = Some(targets.seq);
        self.last_message_ms = Some(now_ms);

        let at_capture = at_capture?;
        let Some(track) = self.selected.filter(|_| self.on) else {
            self.in_view = false;
            return None;
        };
        let Some(selected) = targets.people.iter().find(|p| p.track == track) else {
            // The vision node leaves the person its fast tracker follows out of detection Targets.
            if now_ms.saturating_sub(self.last_seen_ms) > self.config.lost_after_ms / 2 {
                self.in_view = false;
            }
            return None;
        };
        self.in_view = true;
        self.last_seen_ms = now_ms;

        let previous = self.last_box.replace((*selected, at_capture));
        if self.jumped(selected, previous, at_capture) {
            self.drop_selection();
            return Some(track);
        }

        let (aim_x, aim_y) = aim_point(selected, targets.width, targets.height, &self.config);
        let pan = f32::from(at_capture.0)
            + (aim_x - f32::from(targets.width) / 2.0) * self.config.pan_units_per_px;
        let tilt = f32::from(at_capture.1)
            + (aim_y - f32::from(targets.height) / 2.0) * self.config.tilt_units_per_px;
        let captured_ms = now_ms.saturating_sub(u64::from(targets.age_ms));
        self.measure(pan, tilt, captured_ms, selected.w);
        None
    }

    pub fn follow(
        &mut self,
        now_ms: u64,
        present: (u16, u16),
        gimbal: &GimbalConfig,
    ) -> Option<Move> {
        self.selected.filter(|_| self.on)?;
        let estimate = self.estimate?;
        let elapsed_ms = now_ms.saturating_sub(estimate.captured_ms);
        let period_ms = self.config.follow_period_ms.max(1);
        let timing = Timing {
            seconds: elapsed_ms.min(self.config.max_predict_ms) as f32 / 1000.0,
            predicting: elapsed_ms <= self.config.max_predict_ms,
            period_ms,
            share: (period_ms as f32 / self.config.correction_period_ms.max(1) as f32).min(1.0),
        };
        let max_correction_px = self.config.max_step_fraction * estimate.width_px;
        // Steps build on the last goal: a loaded servo stops a few units short and ignores steps smaller than that.
        let goal = self
            .goal
            .unwrap_or((f32::from(present.0), f32::from(present.1)));
        let (pan, pan_speed) = self.axis_follow(
            estimate.pan,
            (goal.0, present.0),
            self.config.pan_units_per_px,
            max_correction_px,
            (gimbal.pan.min, gimbal.pan.max),
            &timing,
        );
        let (tilt, tilt_speed) = self.axis_follow(
            estimate.tilt,
            (goal.1, present.1),
            self.config.tilt_units_per_px,
            max_correction_px,
            (gimbal.tilt.min, gimbal.tilt.max),
            &timing,
        );
        let previous = (round(goal.0), round(goal.1));
        self.goal = Some((pan, tilt));
        let (pan, tilt) = (round(pan) as u16, round(tilt) as u16);
        if (i32::from(pan), i32::from(tilt)) == previous {
            return None;
        }
        Some(Move {
            pan,
            tilt,
            pan_speed,
            tilt_speed,
        })
    }

    pub fn tick(&mut self, now_ms: u64) -> Option<u8> {
        let track = self.selected.filter(|_| self.on)?;
        if now_ms.saturating_sub(self.last_seen_ms) > self.config.lost_after_ms {
            self.drop_selection();
            return Some(track);
        }
        None
    }

    fn drop_selection(&mut self) {
        self.selected = None;
        self.last_box = None;
        self.estimate = None;
        self.goal = None;
        self.in_view = false;
    }

    fn measure(&mut self, pan: f32, tilt: f32, captured_ms: u64, width: u16) {
        let config = self.config;
        let width_px = f32::from(width);
        match &mut self.estimate {
            Some(estimate) if captured_ms < estimate.captured_ms => {}
            Some(estimate) if captured_ms - estimate.captured_ms <= config.lost_after_ms => {
                let seconds = (captured_ms - estimate.captured_ms) as f32 / 1000.0;
                estimate.pan.update(pan, seconds, &config);
                estimate.tilt.update(tilt, seconds, &config);
                estimate.captured_ms = captured_ms;
                estimate.width_px = width_px;
            }
            _ => {
                self.estimate = Some(Estimate {
                    pan: AxisEstimate::new(pan),
                    tilt: AxisEstimate::new(tilt),
                    captured_ms,
                    width_px,
                });
            }
        }
    }

    fn axis_follow(
        &self,
        estimate: AxisEstimate,
        (goal, present): (f32, u16),
        units_per_px: f32,
        max_correction_px: f32,
        (min, max): (u16, u16),
        timing: &Timing,
    ) -> (f32, u16) {
        let units_per_px = abs(units_per_px);
        let wanted = estimate.at(timing.seconds);
        let error = wanted - goal;
        let off = wanted - f32::from(present);
        let correction = if abs(off) <= f32::from(self.config.dead_band_px) * units_per_px {
            0.0
        } else {
            let limit = max_correction_px * units_per_px * timing.share;
            (self.config.gain * error * timing.share).clamp(-limit, limit)
        };
        let feed_forward = if timing.predicting {
            estimate.velocity * timing.period_ms as f32 / 1000.0
        } else {
            0.0
        };
        let target = (goal + feed_forward + correction).clamp(f32::from(min), f32::from(max));
        let distance = round(abs(target - f32::from(present))) as u32;
        let speed = (distance * 1000 / timing.period_ms).clamp(
            u32::from(self.config.min_speed),
            u32::from(self.config.max_speed),
        );
        (target, speed as u16)
    }

    fn jumped(
        &self,
        selected: &Person,
        previous: Option<(Person, (u16, u16))>,
        at_capture: (u16, u16),
    ) -> bool {
        let width = f32::from(selected.w);
        let Some((previous, previous_capture)) = previous else {
            return false;
        };
        let previous_height = f32::from(previous.h);
        let size_jump = if previous.h == 0 {
            0.0
        } else {
            abs(f32::from(selected.h) - previous_height) / previous_height
        };
        let panned = f32::from(at_capture.0) - f32::from(previous_capture.0);
        let tilted = f32::from(at_capture.1) - f32::from(previous_capture.1);
        let dx = (f32::from(selected.x) + width / 2.0)
            - (f32::from(previous.x) + f32::from(previous.w) / 2.0)
            + panned / self.config.pan_units_per_px;
        let dy = (f32::from(selected.y) + f32::from(selected.h) / 2.0)
            - (f32::from(previous.y) + f32::from(previous.h) / 2.0)
            + tilted / self.config.tilt_units_per_px;
        let limit = self.config.max_jump * f32::from(previous.w);
        size_jump > self.config.max_size_jump || dx * dx + dy * dy > limit * limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TurretConfig;
    use heapless::Vec;

    const CFG: AutoAimConfig = AutoAimConfig {
        pan_units_per_px: 0.6,
        tilt_units_per_px: 0.6,
        max_jump: 0.5,
        max_step_fraction: 0.3,
        shoulder_ratio: 0.5,
        bottom_tolerance_px: 2,
        view_bottom_fraction: 1.0,
        ..AutoAimConfig::DEFAULT
    };

    fn person(track: u8, x: u16, y: u16, w: u16, h: u16) -> Person {
        Person {
            track,
            score: 90,
            x,
            y,
            w,
            h,
        }
    }

    fn frame(width: u16, height: u16, seq: u16, people: &[Person]) -> Targets {
        Targets {
            seq,
            age_ms: 100,
            width,
            height,
            people: Vec::from_slice(people).unwrap(),
        }
    }

    fn targets(seq: u16, people: &[Person]) -> Targets {
        frame(320, 240, seq, people)
    }

    fn gimbal() -> GimbalConfig {
        TurretConfig::default().gimbal
    }

    fn following() -> AutoAim {
        let mut aim = AutoAim::new(CFG);
        aim.set(true, Some(1), 0);
        aim
    }

    fn at_chest(x: u16, y: u16) -> Person {
        person(1, x - 60, y - 30, 120, 100)
    }

    struct Servo {
        position: f32,
        goal: f32,
        speed: f32,
        sag: f32,
    }

    impl Servo {
        fn new(position: u16) -> Self {
            Self::sagging(position, 0.0)
        }

        // Under load a real servo stops this many units short of its goal and ignores goals closer than that.
        fn sagging(position: u16, sag: f32) -> Self {
            Self {
                position: f32::from(position),
                goal: f32::from(position),
                speed: 0.0,
                sag,
            }
        }

        fn step_ms(&mut self) {
            let distance = self.goal - self.position;
            if abs(distance) <= self.sag {
                return;
            }
            let distance = distance - self.sag * distance.signum();
            let step = self.speed / 1000.0;
            if abs(distance) <= step {
                self.position += distance;
            } else if distance > 0.0 {
                self.position += step;
            } else {
                self.position -= step;
            }
        }

        fn present(&self) -> u16 {
            round(self.position) as u16
        }

        fn command(&mut self, goal: u16, speed: u16) {
            self.goal = f32::from(goal);
            self.speed = f32::from(speed);
        }
    }

    const FRAME_MS: u64 = 170;
    const AGE_MS: u64 = 100;

    fn simulate(
        world: impl Fn(u64) -> f32,
        jitter_px: u32,
        until_ms: u64,
        on_sample: impl FnMut(u64, u16, f32),
    ) {
        let servo = Servo::new(round(world(0)) as u16);
        simulate_on(servo, FRAME_MS, world, jitter_px, until_ms, on_sample);
    }

    fn simulate_on(
        mut servo: Servo,
        frame_ms: u64,
        world: impl Fn(u64) -> f32,
        jitter_px: u32,
        until_ms: u64,
        mut on_sample: impl FnMut(u64, u16, f32),
    ) {
        let mut aim = following();
        let mut history = PositionHistory::new();
        let mut seq = 0u16;
        let mut noise = 12345u32;
        for t in 0..=until_ms {
            servo.step_ms();
            if t % 20 == 0 {
                let present = (servo.present(), 450);
                history.push(t, present);
                if let Some(m) = aim.follow(t, present, &gimbal()) {
                    servo.command(m.pan, m.pan_speed);
                }
                on_sample(t, present.0, world(t));
            }
            if t >= AGE_MS && (t - AGE_MS) % frame_ms == 0 {
                let captured = t - AGE_MS;
                let Some(at_capture) = history.at(captured) else {
                    continue;
                };
                noise = noise.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let jitter = ((noise >> 16) % (2 * jitter_px + 1)) as f32 - jitter_px as f32;
                let error_px = (world(captured) - f32::from(at_capture.0)) / CFG.pan_units_per_px;
                let x = round(160.0 + error_px + jitter) as u16;
                seq = seq.wrapping_add(1);
                let mut message = targets(seq, &[at_chest(x, 120)]);
                message.age_ms = AGE_MS as u16;
                aim.on_targets(&message, Some(at_capture), t);
            }
        }
    }

    fn walk(speed_units_per_s: f32, until_ms: u64, on_sample: impl FnMut(u64, u16, f32)) {
        simulate(
            |t| 400.0 + speed_units_per_s * t as f32 / 1000.0,
            0,
            until_ms,
            on_sample,
        );
    }

    #[test]
    fn keeps_up_with_a_walking_person() {
        let mut worst = 0.0f32;
        walk(100.0, 4000, |t, present, world| {
            if t >= 2000 {
                worst = worst.max(abs(world - f32::from(present)));
            }
        });
        assert!(worst <= 3.0, "lags {worst} units behind");
    }

    #[test]
    fn reaches_a_still_person_with_a_sagging_servo() {
        let mut settled = 0.0f32;
        simulate_on(
            Servo::sagging(433, 3.0),
            FRAME_MS,
            |_| 400.0,
            0,
            3000,
            |t, present, world| {
                if t >= 2500 {
                    settled = settled.max(abs(world - f32::from(present)));
                }
            },
        );
        assert!(settled <= 4.0, "rests {settled} units off");
    }

    #[test]
    fn keeps_up_with_a_walking_person_on_a_sagging_servo() {
        let mut worst = 0.0f32;
        simulate_on(
            Servo::sagging(400, 3.0),
            FRAME_MS,
            |t| 400.0 + 100.0 * t as f32 / 1000.0,
            0,
            4000,
            |t, present, world| {
                if t >= 2000 {
                    worst = worst.max(abs(world - f32::from(present)));
                }
            },
        );
        assert!(worst <= 6.0, "lags {worst} units behind");
    }

    #[test]
    fn moves_smoothly_behind_a_walking_person() {
        let mut previous = None;
        let mut stalls = 0;
        walk(100.0, 4000, |t, present, _| {
            if t >= 2000 && previous == Some(present) {
                stalls += 1;
            }
            previous = Some(present);
        });
        assert_eq!(stalls, 0, "stood still {stalls} times in 2 s");
    }

    #[test]
    fn stops_with_a_person_who_stops() {
        let stop_ms = 2000;
        let stop_at = 400.0 + 100.0 * stop_ms as f32 / 1000.0;
        let mut overshoot = 0.0f32;
        let mut settled = 0.0f32;
        simulate(
            |t| 400.0 + 100.0 * t.min(stop_ms) as f32 / 1000.0,
            0,
            4000,
            |t, present, _| {
                overshoot = overshoot.max(f32::from(present) - stop_at);
                if t >= 3500 {
                    settled = settled.max(abs(f32::from(present) - stop_at));
                }
            },
        );
        assert!(overshoot <= 40.0, "overshoots by {overshoot} units");
        assert!(settled <= 3.0, "rests {settled} units off");
    }

    #[test]
    fn jittery_boxes_still_track_a_walking_person() {
        let mut worst = 0.0f32;
        simulate(
            |t| 400.0 + 100.0 * t as f32 / 1000.0,
            3,
            4000,
            |t, present, world| {
                if t >= 2000 {
                    worst = worst.max(abs(world - f32::from(present)));
                }
            },
        );
        assert!(worst <= 6.0, "lags {worst} units behind");
    }

    #[test]
    fn jittery_boxes_do_not_shake_the_gimbal_on_a_still_person() {
        let mut worst = 0.0f32;
        simulate(
            |_| 500.0,
            3,
            4000,
            |t, present, world| {
                if t >= 1000 {
                    worst = worst.max(abs(world - f32::from(present)));
                }
            },
        );
        assert!(worst <= 3.0, "wanders {worst} units");
    }

    #[test]
    fn jittery_boxes_at_the_fast_tracker_rate_do_not_shake_the_gimbal() {
        let mut worst = 0.0f32;
        simulate_on(
            Servo::new(500),
            100,
            |_| 500.0,
            3,
            4000,
            |t, present, world| {
                if t >= 1000 {
                    worst = worst.max(abs(world - f32::from(present)));
                }
            },
        );
        assert!(worst <= 3.0, "wanders {worst} units");
    }

    fn travel_on_a_still_person(frame_ms: u64, jitter_px: u32) -> u32 {
        let mut travel = 0u32;
        let mut previous = 500u16;
        simulate_on(
            Servo::new(500),
            frame_ms,
            |_| 500.0,
            jitter_px,
            4000,
            |t, present, _| {
                if t >= 1000 {
                    travel += u32::from(present.abs_diff(previous));
                }
                previous = present;
            },
        );
        travel
    }

    #[test]
    fn more_frames_per_second_do_not_shake_the_gimbal_more() {
        let at_detection_rate = travel_on_a_still_person(170, 10);
        let at_tracker_rate = travel_on_a_still_person(100, 10);
        assert!(
            at_tracker_rate * 10 <= at_detection_rate * 11,
            "{at_tracker_rate} units of travel at 10 Hz vs {at_detection_rate} at 6 Hz"
        );
    }

    #[test]
    fn keeps_up_with_a_walking_person_at_the_fast_tracker_rate() {
        let mut worst = 0.0f32;
        simulate_on(
            Servo::new(400),
            100,
            |t| 400.0 + 100.0 * t as f32 / 1000.0,
            0,
            4000,
            |t, present, world| {
                if t >= 2000 {
                    worst = worst.max(abs(world - f32::from(present)));
                }
            },
        );
        assert!(worst <= 3.0, "lags {worst} units behind");
    }

    #[test]
    fn chest_of_full_body() {
        assert_eq!(
            aim_point(&person(1, 100, 20, 60, 200), 320, 240, &CFG),
            (130.0, 80.0)
        );
    }

    #[test]
    fn chest_of_body_cut_at_bottom_uses_width() {
        assert_eq!(
            aim_point(&person(1, 80, 30, 160, 210), 320, 240, &CFG),
            (160.0, 110.0)
        );
    }

    #[test]
    fn chest_never_above_fraction_of_cut_box() {
        assert_eq!(
            aim_point(&person(1, 100, 100, 80, 140), 320, 240, &CFG),
            (140.0, 142.0)
        );
    }

    #[test]
    fn box_ending_one_row_above_the_frame_bottom_counts_as_cut() {
        assert_eq!(
            aim_point(&person(1, 80, 30, 160, 209), 320, 240, &CFG),
            (160.0, 110.0)
        );
    }

    #[test]
    fn box_ending_two_rows_above_the_frame_bottom_counts_as_cut() {
        assert_eq!(
            aim_point(&person(1, 80, 30, 160, 208), 320, 240, &CFG),
            (160.0, 110.0)
        );
    }

    #[test]
    fn box_ending_three_rows_above_the_frame_bottom_is_a_full_body() {
        assert_eq!(
            aim_point(&person(1, 80, 30, 160, 207), 320, 240, &CFG),
            (160.0, 92.0)
        );
    }

    #[test]
    fn wide_cut_box_aims_no_lower_than_its_bottom() {
        assert_eq!(
            aim_point(&person(1, 0, 199, 320, 40), 320, 240, &CFG),
            (160.0, 239.0)
        );
    }

    #[test]
    fn chest_of_box_touching_top() {
        assert_eq!(
            aim_point(&person(1, 100, 0, 60, 200), 320, 240, &CFG),
            (130.0, 60.0)
        );
    }

    #[test]
    fn chest_of_box_touching_both_edges() {
        assert_eq!(
            aim_point(&person(1, 85, 0, 150, 240), 320, 240, &CFG),
            (160.0, 75.0)
        );
    }

    #[test]
    fn history_returns_nearest_sample() {
        let mut history = PositionHistory::new();
        history.push(0, (500, 450));
        history.push(20, (510, 450));
        assert_eq!(history.at(14), Some((510, 450)));
        assert_eq!(history.at(6), Some((500, 450)));
    }

    #[test]
    fn history_is_none_when_too_old_or_empty() {
        let mut history = PositionHistory::new();
        assert_eq!(history.at(0), None);
        history.push(1000, (500, 450));
        history.push(1020, (510, 450));
        assert_eq!(history.at(500), None);
        assert_eq!(history.at(1100), None);
        history.clear();
        assert_eq!(history.at(1000), None);
    }

    #[test]
    fn history_keeps_the_last_64() {
        let mut history = PositionHistory::new();
        for i in 0..100u64 {
            history.push(i * 20, (i as u16, 0));
        }
        assert_eq!(history.at(0), None);
        assert_eq!(history.at(99 * 20), Some((99, 0)));
        assert_eq!(history.at(36 * 20), Some((36, 0)));
    }

    fn step(
        aim: &mut AutoAim,
        message: &Targets,
        at_capture: (u16, u16),
        now_ms: u64,
    ) -> Option<Move> {
        aim.on_targets(message, Some(at_capture), now_ms);
        aim.follow(now_ms, at_capture, &gimbal())
    }

    #[test]
    fn follow_holds_until_the_first_targets() {
        let mut aim = following();
        assert_eq!(aim.follow(100, (500, 450), &gimbal()), None);
    }

    #[test]
    fn off_holds() {
        let mut aim = following();
        aim.set(false, None, 0);
        let moved = step(
            &mut aim,
            &targets(1, &[at_chest(200, 120)]),
            (500, 450),
            100,
        );
        assert_eq!(moved, None);
    }

    #[test]
    fn centred_person_holds() {
        let mut aim = following();
        let moved = step(
            &mut aim,
            &targets(1, &[at_chest(163, 117)]),
            (500, 450),
            100,
        );
        assert_eq!(moved, None);
    }

    #[test]
    fn person_right_of_centre_raises_pan() {
        let mut aim = following();
        let m = step(
            &mut aim,
            &targets(1, &[at_chest(200, 120)]),
            (500, 450),
            100,
        )
        .unwrap();
        assert!(m.pan > 500, "{m:?}");
        assert_eq!(m.tilt, 450);
    }

    #[test]
    fn person_below_centre_raises_tilt() {
        let mut aim = following();
        let m = step(
            &mut aim,
            &targets(1, &[at_chest(160, 160)]),
            (500, 450),
            100,
        )
        .unwrap();
        assert!(m.tilt > 450, "{m:?}");
        assert_eq!(m.pan, 500);
    }

    #[test]
    fn move_is_clamped_to_gimbal_limits() {
        let mut aim = following();
        let m = step(
            &mut aim,
            &targets(1, &[at_chest(160, 220)]),
            (500, 598),
            100,
        )
        .unwrap();
        assert_eq!(m.tilt, 600);
    }

    #[test]
    fn correction_closes_gain_times_the_error_per_interval() {
        let mut aim = following();
        let m = step(
            &mut aim,
            &targets(1, &[at_chest(200, 120)]),
            (500, 450),
            100,
        )
        .unwrap();
        assert_eq!((m.pan, m.tilt), (502, 450));
    }

    #[test]
    fn speed_covers_the_step_in_one_follow_period() {
        let mut aim = following();
        let m = step(
            &mut aim,
            &targets(1, &[at_chest(200, 120)]),
            (500, 450),
            100,
        )
        .unwrap();
        assert_eq!((m.pan_speed, m.tilt_speed), (100, 20));
    }

    #[test]
    fn correction_is_capped_to_a_fraction_of_the_box_width() {
        let mut aim = following();
        let narrow = person(1, 170, 90, 60, 100);
        let m = step(&mut aim, &targets(1, &[narrow]), (500, 450), 100).unwrap();
        assert_eq!(m.pan, 501);
    }

    #[test]
    fn correction_rate_does_not_depend_on_the_message_rate() {
        let people = [at_chest(200, 120)];
        let mut detection_rate = following();
        let mut fast_rate = following();
        for i in 0..20u16 {
            detection_rate.on_targets(
                &targets(1 + i, &people),
                Some((500, 450)),
                100 + u64::from(i) * 170,
            );
            fast_rate.on_targets(
                &targets(1 + i, &people),
                Some((500, 450)),
                3330 + u64::from(i) * 50,
            );
        }
        assert_eq!(
            detection_rate.follow(3330, (500, 450), &gimbal()),
            fast_rate.follow(4280, (500, 450), &gimbal())
        );
    }

    #[test]
    fn uses_the_frame_size_not_320x240() {
        let mut aim = following();
        let p = person(1, 300, 180, 120, 200);
        let m = step(&mut aim, &frame(640, 480, 1, &[p]), (500, 450), 100).unwrap();
        assert_eq!((m.pan, m.tilt), (502, 450));
    }

    #[test]
    fn stale_or_duplicate_seq_is_ignored() {
        let mut aim = following();
        aim.on_targets(&targets(5, &[at_chest(200, 120)]), Some((500, 450)), 100);
        let left = [at_chest(120, 120)];
        aim.on_targets(&targets(5, &left), Some((500, 450)), 200);
        aim.on_targets(&targets(4, &left), Some((500, 450)), 300);
        let m = aim.follow(300, (500, 450), &gimbal()).unwrap();
        assert!(m.pan > 500, "{m:?}");
    }

    #[test]
    fn seq_wrap_counts_as_newer() {
        let mut aim = following();
        aim.on_targets(
            &targets(65535, &[at_chest(160, 120)]),
            Some((500, 450)),
            100,
        );
        let m = step(
            &mut aim,
            &targets(0, &[at_chest(200, 120)]),
            (500, 450),
            200,
        )
        .unwrap();
        assert!(m.pan > 500, "{m:?}");
    }

    #[test]
    fn vision_reboot_restarts_the_sequence() {
        let mut aim = following();
        aim.on_targets(&targets(1000, &[at_chest(160, 120)]), Some((500, 450)), 100);
        let moved = step(
            &mut aim,
            &targets(1, &[at_chest(200, 120)]),
            (500, 450),
            2000,
        );
        assert!(moved.is_some());
    }

    #[test]
    fn seq_is_tracked_while_off() {
        let mut aim = AutoAim::new(CFG);
        let people = [at_chest(200, 120)];
        aim.on_targets(&targets(5, &people), Some((500, 450)), 100);
        aim.set(true, Some(1), 150);
        assert_eq!(step(&mut aim, &targets(5, &people), (500, 450), 200), None);
    }

    #[test]
    fn message_without_a_position_sample_is_counted_but_not_measured() {
        let mut aim = following();
        let people = [at_chest(200, 120)];
        aim.on_targets(&targets(5, &people), None, 100);
        assert_eq!(aim.follow(100, (500, 450), &gimbal()), None);
        assert_eq!(step(&mut aim, &targets(5, &people), (500, 450), 200), None);
        assert!(step(&mut aim, &targets(6, &people), (500, 450), 300).is_some());
    }

    #[test]
    fn coasts_briefly_then_rests_when_frames_stop() {
        let mut aim = following();
        let mut present = (500, 450);
        let mut now = 0;
        for i in 0..10u16 {
            now = 100 + u64::from(i) * 170;
            aim.on_targets(
                &targets(1 + i, &[at_chest(130 + i * 10, 120)]),
                Some((500, 450)),
                now,
            );
        }
        let last_capture = now - 100;
        let mut moved_at = Vec::<u64, 128>::new();
        for t in (now..last_capture + 2000).step_by(20) {
            if let Some(m) = aim.follow(t, present, &gimbal()) {
                present = (m.pan, m.tilt);
                moved_at.push(t).unwrap();
            }
        }
        let last_move = *moved_at.last().unwrap();
        assert!(
            last_move > last_capture + CFG.max_predict_ms / 2,
            "{moved_at:?}"
        );
        assert!(last_move < last_capture + 1000, "{moved_at:?}");
    }

    fn walked(aim: &mut AutoAim) -> u64 {
        let mut now = 0;
        for i in 0..10u16 {
            now = 100 + u64::from(i) * 170;
            aim.on_targets(
                &targets(1 + i, &[at_chest(130 + i * 10, 120)]),
                Some((500, 450)),
                now,
            );
        }
        now
    }

    fn stale(seq: u16, x: u16) -> Targets {
        let mut message = targets(seq, &[at_chest(x, 120)]);
        message.age_ms = 300;
        message
    }

    #[test]
    fn older_capture_does_not_reset_the_estimate() {
        let mut aim = following();
        let mut twin = following();
        let now = walked(&mut aim);
        walked(&mut twin);
        let lost = aim.on_targets(&stale(11, 180), Some((500, 450)), now + 20);
        assert_eq!(lost, None);
        assert_eq!(aim.estimate, twin.estimate);
    }

    #[test]
    fn older_capture_still_counts_for_the_jump_check() {
        let mut aim = following();
        let now = walked(&mut aim);
        let lost = aim.on_targets(&stale(11, 120), Some((500, 450)), now + 20);
        assert_eq!(lost, Some(1));
    }

    #[test]
    fn older_capture_keeps_the_person_in_view() {
        let mut aim = following();
        let now = walked(&mut aim);
        aim.on_targets(&stale(11, 200), Some((500, 450)), now + 20);
        assert!(aim.status().in_view);
        assert_eq!(aim.tick(now + 20 + CFG.lost_after_ms - 1), None);
    }

    #[test]
    fn targets_without_the_followed_person_keep_them_in_view_briefly() {
        let mut aim = following();
        aim.on_targets(&targets(1, &[at_chest(160, 120)]), Some((500, 450)), 100);
        let others = [person(2, 250, 40, 40, 100)];
        aim.on_targets(&targets(2, &others), Some((500, 450)), 150);
        assert!(aim.status().in_view);
        aim.on_targets(
            &targets(3, &others),
            Some((500, 450)),
            100 + CFG.lost_after_ms / 2 + 1,
        );
        assert!(!aim.status().in_view);
    }

    #[test]
    fn overlapping_person_keeps_selection() {
        let mut aim = following();
        let people = [person(1, 100, 20, 60, 200), person(2, 140, 20, 60, 200)];
        assert_eq!(
            aim.on_targets(&targets(1, &people), Some((500, 450)), 100),
            None
        );
        assert_eq!(aim.status().selected, Some(1));
    }

    #[test]
    fn ghost_box_beside_a_close_person_keeps_selection() {
        let mut aim = following();
        let people = [person(1, 0, 27, 178, 169), person(2, 194, 86, 62, 104)];
        assert_eq!(
            aim.on_targets(&targets(1, &people), Some((500, 450)), 100),
            None
        );
        assert_eq!(aim.status().selected, Some(1));
    }

    #[test]
    fn last_box_is_the_selected_persons_latest_box() {
        let mut aim = following();
        assert_eq!(aim.last_box(), None);
        let people = [person(1, 100, 40, 60, 120), person(2, 200, 40, 60, 120)];
        aim.on_targets(&targets(1, &people), Some((500, 450)), 100);
        assert_eq!(aim.last_box(), Some(people[0]));
    }

    fn second_frame(
        first: Person,
        at_first: (u16, u16),
        second: Person,
        at_second: (u16, u16),
    ) -> (AutoAim, Option<u8>) {
        let mut aim = following();
        aim.on_targets(&targets(1, &[first]), Some(at_first), 100);
        let lost = aim.on_targets(&targets(2, &[second]), Some(at_second), 200);
        (aim, lost)
    }

    #[test]
    fn size_jump_drops_selection() {
        let (_, lost) = second_frame(
            person(1, 100, 20, 60, 200),
            (500, 450),
            person(1, 100, 20, 60, 290),
            (500, 450),
        );
        assert_eq!(lost, Some(1));
    }

    #[test]
    fn position_jump_drops_selection() {
        let (_, lost) = second_frame(
            person(1, 100, 20, 60, 200),
            (500, 450),
            person(1, 140, 20, 60, 200),
            (500, 450),
        );
        assert_eq!(lost, Some(1));
    }

    #[test]
    fn dropped_selection_stops_following() {
        let (mut aim, _) = second_frame(
            person(1, 100, 20, 60, 200),
            (500, 450),
            person(1, 140, 20, 60, 200),
            (500, 450),
        );
        assert_eq!(aim.follow(200, (500, 450), &gimbal()), None);
    }

    #[test]
    fn moderate_motion_keeps_selection() {
        let (_, lost) = second_frame(
            person(1, 100, 20, 60, 200),
            (500, 450),
            person(1, 115, 20, 60, 220),
            (500, 450),
        );
        assert_eq!(lost, None);
    }

    #[test]
    fn person_standing_still_while_the_gimbal_panned_keeps_selection() {
        let (_, lost) = second_frame(
            person(1, 100, 20, 60, 200),
            (500, 450),
            person(1, 50, 20, 60, 200),
            (530, 450),
        );
        assert_eq!(lost, None);
    }

    #[test]
    fn person_standing_still_while_the_gimbal_tilted_keeps_selection() {
        let (_, lost) = second_frame(
            person(1, 130, 60, 60, 150),
            (500, 450),
            person(1, 130, 10, 60, 150),
            (500, 480),
        );
        assert_eq!(lost, None);
    }

    #[test]
    fn person_jumping_against_the_gimbal_motion_drops_selection() {
        let (_, lost) = second_frame(
            person(1, 100, 20, 60, 200),
            (500, 450),
            person(1, 120, 20, 60, 200),
            (530, 450),
        );
        assert_eq!(lost, Some(1));
    }

    #[test]
    fn zero_height_previous_box_skips_the_size_check() {
        let (_, lost) = second_frame(
            person(1, 100, 20, 60, 0),
            (500, 450),
            person(1, 100, 20, 60, 10),
            (500, 450),
        );
        assert_eq!(lost, None);
    }

    #[test]
    fn negative_units_per_px_mirrors_the_move_and_the_motion_check() {
        let mut aim = AutoAim::new(AutoAimConfig {
            pan_units_per_px: -0.6,
            ..CFG
        });
        aim.set(true, Some(1), 0);
        let m = step(
            &mut aim,
            &targets(1, &[at_chest(200, 120)]),
            (500, 450),
            100,
        )
        .unwrap();
        assert_eq!(m.pan, 498);
        let lost = aim.on_targets(
            &targets(2, &[person(1, 108, 90, 120, 100)]),
            Some((481, 450)),
            200,
        );
        assert_eq!(lost, None);
    }

    #[test]
    fn reselecting_forgets_the_previous_person() {
        let mut aim = following();
        aim.on_targets(&targets(1, &[at_chest(200, 120)]), Some((500, 450)), 100);
        aim.set(true, Some(2), 150);
        assert_eq!(aim.follow(150, (500, 450), &gimbal()), None);
    }

    #[test]
    fn missing_track_times_out() {
        let mut aim = following();
        let other = [person(2, 100, 20, 60, 200)];
        assert_eq!(
            aim.on_targets(&targets(1, &other), Some((500, 450)), 100),
            None
        );
        assert_eq!(
            aim.on_targets(&targets(2, &other), Some((500, 450)), 300),
            None
        );
        assert!(!aim.status().in_view);
        assert_eq!(aim.tick(599), None);
        assert_eq!(aim.tick(601), Some(1));
        assert_eq!(aim.tick(700), None);
        assert!(aim.status().on);
        assert_eq!(aim.status().selected, None);
    }

    #[test]
    fn no_targets_at_all_times_out() {
        let mut aim = following();
        assert_eq!(aim.tick(601), Some(1));
    }

    #[test]
    fn in_view_follows_the_latest_targets() {
        let mut aim = following();
        aim.on_targets(&targets(1, &[at_chest(200, 120)]), Some((500, 450)), 100);
        assert!(aim.status().in_view);
    }

    #[test]
    fn turn_off_clears_everything() {
        let mut aim = following();
        aim.on_targets(&targets(1, &[at_chest(200, 120)]), Some((500, 450)), 100);
        aim.turn_off();
        assert_eq!(
            aim.status(),
            AutoAimStatus {
                on: false,
                selected: None,
                in_view: false
            }
        );
        assert_eq!(aim.follow(100, (500, 450), &gimbal()), None);
    }

    #[test]
    fn tick_after_turn_off_is_none() {
        let mut aim = following();
        aim.turn_off();
        assert_eq!(aim.tick(10_000), None);
    }

    #[test]
    fn person_just_below_keeps_selection() {
        let mut aim = following();
        let people = [person(1, 100, 20, 60, 100), person(2, 100, 130, 60, 100)];
        assert_eq!(
            aim.on_targets(&targets(1, &people), Some((500, 450)), 100),
            None
        );
    }

    #[test]
    fn estimate_learns_a_constant_velocity() {
        let mut axis = AxisEstimate::new(100.0);
        for i in 1..=20 {
            axis.update(100.0 + 50.0 * i as f32 * 0.17, 0.17, &CFG);
        }
        assert!(abs(axis.velocity - 50.0) < 0.5, "{axis:?}");
        assert!(
            abs(axis.position - (100.0 + 50.0 * 20.0 * 0.17)) < 0.5,
            "{axis:?}"
        );
    }

    #[test]
    fn defaults_match_the_measured_turret() {
        let config = AutoAimConfig::DEFAULT;
        assert_eq!(config.pan_units_per_px, 1.05);
        assert_eq!(config.tilt_units_per_px, 1.05);
        assert_eq!(config.max_step_fraction, 0.6);
        assert_eq!(config.max_jump, 1.0);
    }

    #[test]
    fn body_hidden_by_the_barrel_counts_as_cut_off() {
        let standing_behind_barrel = person(1, 141, 98, 47, 80);
        assert_eq!(
            aim_point(&standing_behind_barrel, 320, 240, &AutoAimConfig::DEFAULT),
            (164.5, 133.5)
        );
    }

    #[test]
    fn whole_body_above_the_barrel_aims_at_the_chest_fraction() {
        let small_full_body = person(1, 141, 40, 40, 100);
        assert_eq!(
            aim_point(&small_full_body, 320, 240, &AutoAimConfig::DEFAULT),
            (161.0, 70.0)
        );
    }
}
