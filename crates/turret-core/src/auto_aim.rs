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
    pub default_interval_ms: u32,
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
        default_interval_ms: 170,
    };
}

impl Default for AutoAimConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

const HISTORY_LEN: usize = 64;
const HISTORY_TOLERANCE_MS: u64 = 50;
const INTERVAL_WEIGHT: f32 = 0.3;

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
pub enum Step {
    Hold,
    Move(Move),
    Lost(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoAimStatus {
    pub on: bool,
    pub selected: Option<u8>,
    pub in_view: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct AutoAim {
    config: AutoAimConfig,
    on: bool,
    selected: Option<u8>,
    last_box: Option<(Person, (u16, u16))>,
    last_seen_ms: u64,
    last_seq: Option<u16>,
    last_message_ms: Option<u64>,
    interval_ms: f32,
    in_view: bool,
}

impl AutoAim {
    pub fn new(config: AutoAimConfig) -> Self {
        Self {
            config,
            on: false,
            selected: None,
            last_box: None,
            last_seen_ms: 0,
            last_seq: None,
            last_message_ms: None,
            interval_ms: config.default_interval_ms as f32,
            in_view: false,
        }
    }

    pub fn set(&mut self, on: bool, track: Option<u8>, now_ms: u64) {
        if !on {
            self.turn_off();
            return;
        }
        self.on = true;
        self.selected = track;
        self.last_box = None;
        self.last_seen_ms = now_ms;
        self.in_view = false;
    }

    pub fn turn_off(&mut self) {
        self.on = false;
        self.selected = None;
        self.last_box = None;
        self.in_view = false;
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
        gimbal: &GimbalConfig,
        now_ms: u64,
    ) -> Step {
        let link_restarted = self
            .last_message_ms
            .is_some_and(|last| now_ms.saturating_sub(last) > self.config.lost_after_ms);
        if let Some(last) = self.last_seq.filter(|_| !link_restarted) {
            if (targets.seq.wrapping_sub(last) as i16) <= 0 {
                return Step::Hold;
            }
        }
        self.last_seq = Some(targets.seq);
        self.update_interval(now_ms);

        let Some(at_capture) = at_capture else {
            return Step::Hold;
        };
        let Some(track) = self.selected.filter(|_| self.on) else {
            self.in_view = false;
            return Step::Hold;
        };
        let Some(selected) = targets.people.iter().find(|p| p.track == track) else {
            self.in_view = false;
            return Step::Hold;
        };
        self.in_view = true;
        self.last_seen_ms = now_ms;

        let previous = self.last_box.replace((*selected, at_capture));
        if self.jumped(selected, previous, at_capture) {
            self.selected = None;
            self.last_box = None;
            self.in_view = false;
            return Step::Lost(track);
        }

        let (aim_x, aim_y) = aim_point(selected, targets.width, targets.height, &self.config);
        let error_x = aim_x - f32::from(targets.width) / 2.0;
        let error_y = aim_y - f32::from(targets.height) / 2.0;
        let dead_band = f32::from(self.config.dead_band_px);
        if abs(error_x) <= dead_band && abs(error_y) <= dead_band {
            return Step::Hold;
        }

        let max_shift = self.config.max_step_fraction * f32::from(selected.w);
        let (pan, pan_speed) = self.axis_move(
            at_capture.0,
            error_x,
            self.config.pan_units_per_px,
            max_shift,
            (gimbal.pan.min, gimbal.pan.max),
        );
        let (tilt, tilt_speed) = self.axis_move(
            at_capture.1,
            error_y,
            self.config.tilt_units_per_px,
            max_shift,
            (gimbal.tilt.min, gimbal.tilt.max),
        );
        Step::Move(Move {
            pan,
            tilt,
            pan_speed,
            tilt_speed,
        })
    }

    pub fn tick(&mut self, now_ms: u64) -> Option<u8> {
        let track = self.selected.filter(|_| self.on)?;
        if now_ms.saturating_sub(self.last_seen_ms) > self.config.lost_after_ms {
            self.selected = None;
            self.last_box = None;
            self.in_view = false;
            return Some(track);
        }
        None
    }

    fn update_interval(&mut self, now_ms: u64) {
        if let Some(previous) = self.last_message_ms {
            let gap = now_ms.saturating_sub(previous);
            if gap <= self.config.lost_after_ms {
                self.interval_ms += INTERVAL_WEIGHT * (gap as f32 - self.interval_ms);
            }
        }
        self.last_message_ms = Some(now_ms);
    }

    fn axis_move(
        &self,
        from: u16,
        error_px: f32,
        units_per_px: f32,
        max_shift_px: f32,
        (min, max): (u16, u16),
    ) -> (u16, u16) {
        let shift_px = (self.config.gain * error_px).clamp(-max_shift_px, max_shift_px);
        let target = round(f32::from(from) + shift_px * units_per_px);
        let target = target.clamp(i32::from(min), i32::from(max)) as u16;
        let distance = u32::from(target.abs_diff(from));
        let interval = (self.interval_ms as u32).max(1);
        let speed = (distance * 1000 / interval).clamp(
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

    #[test]
    fn off_holds() {
        let mut aim = following();
        aim.set(false, None, 0);
        let step = aim.on_targets(
            &targets(1, &[at_chest(200, 120)]),
            Some((500, 450)),
            &gimbal(),
            100,
        );
        assert_eq!(step, Step::Hold);
    }

    #[test]
    fn centred_person_holds() {
        let mut aim = following();
        let step = aim.on_targets(
            &targets(1, &[at_chest(163, 117)]),
            Some((500, 450)),
            &gimbal(),
            100,
        );
        assert_eq!(step, Step::Hold);
    }

    #[test]
    fn person_right_of_centre_raises_pan() {
        let mut aim = following();
        let step = aim.on_targets(
            &targets(1, &[at_chest(200, 120)]),
            Some((500, 450)),
            &gimbal(),
            100,
        );
        match step {
            Step::Move(m) => {
                assert_eq!((m.pan, m.tilt), (519, 450));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn person_below_centre_raises_tilt() {
        let mut aim = following();
        let step = aim.on_targets(
            &targets(1, &[at_chest(160, 160)]),
            Some((500, 450)),
            &gimbal(),
            100,
        );
        match step {
            Step::Move(m) => assert_eq!((m.pan, m.tilt), (500, 469)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn move_is_clamped_to_gimbal_limits() {
        let mut aim = following();
        let step = aim.on_targets(
            &targets(1, &[at_chest(160, 220)]),
            Some((500, 598)),
            &gimbal(),
            100,
        );
        match step {
            Step::Move(m) => assert_eq!(m.tilt, 600),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn speed_covers_the_move_in_one_interval() {
        let mut aim = following();
        let step = aim.on_targets(
            &targets(1, &[at_chest(200, 120)]),
            Some((500, 450)),
            &gimbal(),
            100,
        );
        match step {
            Step::Move(m) => assert_eq!((m.pan_speed, m.tilt_speed), (111, 20)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn interval_follows_the_message_rate() {
        let mut aim = following();
        let people = [at_chest(200, 120)];
        aim.on_targets(&targets(1, &people), Some((500, 450)), &gimbal(), 100);
        let mut speed = 0;
        for i in 0..40u16 {
            let step = aim.on_targets(
                &targets(2 + i, &people),
                Some((500, 450)),
                &gimbal(),
                200 + u64::from(i) * 100,
            );
            if let Step::Move(m) = step {
                speed = m.pan_speed;
            }
        }
        assert!((185..=195).contains(&speed), "{speed}");
    }

    #[test]
    fn uses_the_frame_size_not_320x240() {
        let mut aim = following();
        let p = person(1, 300, 180, 120, 200);
        let step = aim.on_targets(&frame(640, 480, 1, &[p]), Some((500, 450)), &gimbal(), 100);
        match step {
            Step::Move(m) => assert_eq!((m.pan, m.tilt), (519, 450)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn stale_or_duplicate_seq_holds() {
        let mut aim = following();
        let people = [at_chest(200, 120)];
        let first = aim.on_targets(&targets(5, &people), Some((500, 450)), &gimbal(), 100);
        assert!(matches!(first, Step::Move(_)));
        assert_eq!(
            aim.on_targets(&targets(5, &people), Some((500, 450)), &gimbal(), 200),
            Step::Hold
        );
        assert_eq!(
            aim.on_targets(&targets(4, &people), Some((500, 450)), &gimbal(), 300),
            Step::Hold
        );
    }

    #[test]
    fn seq_wrap_counts_as_newer() {
        let mut aim = following();
        let people = [at_chest(200, 120)];
        aim.on_targets(&targets(65535, &people), Some((500, 450)), &gimbal(), 100);
        let step = aim.on_targets(&targets(0, &people), Some((500, 450)), &gimbal(), 200);
        assert!(matches!(step, Step::Move(_)));
    }

    #[test]
    fn overlapping_person_keeps_selection() {
        let mut aim = following();
        let people = [person(1, 100, 20, 60, 200), person(2, 140, 20, 60, 200)];
        let step = aim.on_targets(&targets(1, &people), Some((500, 450)), &gimbal(), 100);
        assert!(!matches!(step, Step::Lost(_)));
        assert_eq!(aim.status().selected, Some(1));
    }

    #[test]
    fn ghost_box_beside_a_close_person_keeps_selection() {
        let mut aim = following();
        let people = [person(1, 0, 27, 178, 169), person(2, 194, 86, 62, 104)];
        let step = aim.on_targets(&targets(1, &people), Some((500, 450)), &gimbal(), 100);
        assert!(!matches!(step, Step::Lost(_)));
        assert_eq!(aim.status().selected, Some(1));
    }

    #[test]
    fn size_jump_drops_selection() {
        let mut aim = following();
        aim.on_targets(
            &targets(1, &[person(1, 100, 20, 60, 200)]),
            Some((500, 450)),
            &gimbal(),
            100,
        );
        let step = aim.on_targets(
            &targets(2, &[person(1, 100, 20, 60, 290)]),
            Some((500, 450)),
            &gimbal(),
            200,
        );
        assert_eq!(step, Step::Lost(1));
    }

    #[test]
    fn position_jump_drops_selection() {
        let mut aim = following();
        aim.on_targets(
            &targets(1, &[person(1, 100, 20, 60, 200)]),
            Some((500, 450)),
            &gimbal(),
            100,
        );
        let step = aim.on_targets(
            &targets(2, &[person(1, 140, 20, 60, 200)]),
            Some((500, 450)),
            &gimbal(),
            200,
        );
        assert_eq!(step, Step::Lost(1));
    }

    #[test]
    fn moderate_motion_keeps_selection() {
        let mut aim = following();
        aim.on_targets(
            &targets(1, &[person(1, 100, 20, 60, 200)]),
            Some((500, 450)),
            &gimbal(),
            100,
        );
        let step = aim.on_targets(
            &targets(2, &[person(1, 115, 20, 60, 220)]),
            Some((500, 450)),
            &gimbal(),
            200,
        );
        assert!(!matches!(step, Step::Lost(_)));
    }

    #[test]
    fn person_standing_still_while_the_gimbal_panned_keeps_selection() {
        let mut aim = following();
        aim.on_targets(
            &targets(1, &[person(1, 100, 20, 60, 200)]),
            Some((500, 450)),
            &gimbal(),
            100,
        );
        let step = aim.on_targets(
            &targets(2, &[person(1, 50, 20, 60, 200)]),
            Some((530, 450)),
            &gimbal(),
            200,
        );
        assert!(!matches!(step, Step::Lost(_)), "{step:?}");
    }

    #[test]
    fn person_standing_still_while_the_gimbal_tilted_keeps_selection() {
        let mut aim = following();
        aim.on_targets(
            &targets(1, &[person(1, 130, 60, 60, 150)]),
            Some((500, 450)),
            &gimbal(),
            100,
        );
        let step = aim.on_targets(
            &targets(2, &[person(1, 130, 10, 60, 150)]),
            Some((500, 480)),
            &gimbal(),
            200,
        );
        assert!(!matches!(step, Step::Lost(_)), "{step:?}");
    }

    #[test]
    fn person_jumping_against_the_gimbal_motion_drops_selection() {
        let mut aim = following();
        aim.on_targets(
            &targets(1, &[person(1, 100, 20, 60, 200)]),
            Some((500, 450)),
            &gimbal(),
            100,
        );
        let step = aim.on_targets(
            &targets(2, &[person(1, 120, 20, 60, 200)]),
            Some((530, 450)),
            &gimbal(),
            200,
        );
        assert_eq!(step, Step::Lost(1));
    }

    #[test]
    fn negative_units_per_px_mirrors_the_move_and_the_motion_check() {
        let mut aim = AutoAim::new(AutoAimConfig {
            pan_units_per_px: -0.6,
            ..CFG
        });
        aim.set(true, Some(1), 0);
        let step = aim.on_targets(
            &targets(1, &[at_chest(200, 120)]),
            Some((500, 450)),
            &gimbal(),
            100,
        );
        assert!(matches!(step, Step::Move(m) if m.pan == 481), "{step:?}");
        let step = aim.on_targets(
            &targets(2, &[person(1, 108, 90, 120, 100)]),
            Some((481, 450)),
            &gimbal(),
            200,
        );
        assert!(!matches!(step, Step::Lost(_)), "{step:?}");
    }

    #[test]
    fn correction_is_capped_to_a_fraction_of_the_box_width() {
        let mut aim = following();
        let step = aim.on_targets(
            &targets(1, &[person(1, 170, 90, 60, 100)]),
            Some((500, 450)),
            &gimbal(),
            100,
        );
        match step {
            Step::Move(m) => assert_eq!((m.pan, m.tilt), (511, 450)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn missing_track_times_out() {
        let mut aim = following();
        let other = [person(2, 100, 20, 60, 200)];
        assert_eq!(
            aim.on_targets(&targets(1, &other), Some((500, 450)), &gimbal(), 100),
            Step::Hold
        );
        assert_eq!(
            aim.on_targets(&targets(2, &other), Some((500, 450)), &gimbal(), 300),
            Step::Hold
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
        aim.on_targets(
            &targets(1, &[at_chest(200, 120)]),
            Some((500, 450)),
            &gimbal(),
            100,
        );
        assert!(aim.status().in_view);
    }

    #[test]
    fn turn_off_clears_everything() {
        let mut aim = following();
        aim.on_targets(
            &targets(1, &[at_chest(200, 120)]),
            Some((500, 450)),
            &gimbal(),
            100,
        );
        aim.turn_off();
        assert_eq!(
            aim.status(),
            AutoAimStatus {
                on: false,
                selected: None,
                in_view: false
            }
        );
    }

    #[test]
    fn vision_reboot_restarts_the_sequence() {
        let mut aim = following();
        let people = [at_chest(200, 120)];
        aim.on_targets(&targets(1000, &people), Some((500, 450)), &gimbal(), 100);
        let step = aim.on_targets(&targets(1, &people), Some((500, 450)), &gimbal(), 2000);
        assert!(matches!(step, Step::Move(_)));
    }

    #[test]
    fn long_gap_does_not_skew_the_interval() {
        let mut aim = following();
        let people = [at_chest(200, 120)];
        aim.on_targets(&targets(1000, &people), Some((500, 450)), &gimbal(), 100);
        let step = aim.on_targets(&targets(1, &people), Some((500, 450)), &gimbal(), 2000);
        match step {
            Step::Move(m) => assert_eq!(m.pan_speed, 111),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn zero_height_previous_box_skips_the_size_check() {
        let mut aim = following();
        aim.on_targets(
            &targets(1, &[person(1, 100, 20, 60, 0)]),
            Some((500, 450)),
            &gimbal(),
            100,
        );
        let step = aim.on_targets(
            &targets(2, &[person(1, 100, 20, 60, 10)]),
            Some((500, 450)),
            &gimbal(),
            200,
        );
        assert!(!matches!(step, Step::Lost(_)));
    }

    #[test]
    fn seq_is_tracked_while_off() {
        let mut aim = AutoAim::new(CFG);
        let people = [at_chest(200, 120)];
        aim.on_targets(&targets(5, &people), Some((500, 450)), &gimbal(), 100);
        aim.set(true, Some(1), 150);
        assert_eq!(
            aim.on_targets(&targets(5, &people), Some((500, 450)), &gimbal(), 200),
            Step::Hold
        );
    }

    #[test]
    fn message_without_a_position_sample_is_counted_but_holds() {
        let mut aim = following();
        let people = [at_chest(200, 120)];
        assert_eq!(
            aim.on_targets(&targets(5, &people), None, &gimbal(), 100),
            Step::Hold
        );
        assert_eq!(
            aim.on_targets(&targets(5, &people), Some((500, 450)), &gimbal(), 200),
            Step::Hold
        );
        assert!(matches!(
            aim.on_targets(&targets(6, &people), Some((500, 450)), &gimbal(), 300),
            Step::Move(_)
        ));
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
        let step = aim.on_targets(&targets(1, &people), Some((500, 450)), &gimbal(), 100);
        assert!(!matches!(step, Step::Lost(_)));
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
