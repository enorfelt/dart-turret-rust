use std::collections::VecDeque;

use turret_core::auto_aim::{AutoAim, AutoAimConfig, AutoAimStatus, PositionHistory};
use turret_core::remote::RemoteEvent;
use turret_proto::{Message, Targets};

use crate::ble::Remote;
use crate::gimbal::Gimbal;

const LINK_TIMEOUT_MS: u64 = 1_500;
const RETRY_PERIOD_MS: u64 = 1_000;
const FAILURES_BEFORE_RETRY_PERIOD: u32 = 3;
const FAILURE_LOG_PERIOD_MS: u64 = 1_000;
const TARGETS_WINDOW_MS: u64 = 1_000;

pub struct Tracking {
    auto_aim: AutoAim,
    history: PositionHistory,
    sample_period_ms: u64,
    next_sample_ms: u64,
    failed_reads: u32,
    next_failure_log_ms: u64,
    last_heard_ms: Option<u64>,
    targets_at_ms: VecDeque<u64>,
}

impl Tracking {
    pub fn new(config: AutoAimConfig) -> Self {
        Self {
            auto_aim: AutoAim::new(config),
            history: PositionHistory::new(),
            sample_period_ms: u64::from(config.follow_period_ms),
            next_sample_ms: 0,
            failed_reads: 0,
            next_failure_log_ms: 0,
            last_heard_ms: None,
            targets_at_ms: VecDeque::new(),
        }
    }

    pub fn set(&mut self, on: bool, track: Option<u8>, now_ms: u64) {
        self.auto_aim.set(on, track, now_ms);
    }

    pub fn turn_off(&mut self) {
        self.auto_aim.turn_off();
    }

    pub fn status(&self) -> AutoAimStatus {
        self.auto_aim.status()
    }

    pub fn link_up(&self, now_ms: u64) -> bool {
        self.last_heard_ms
            .is_some_and(|heard_ms| now_ms.saturating_sub(heard_ms) <= LINK_TIMEOUT_MS)
    }

    pub fn last_heard_ms(&self) -> Option<u64> {
        self.last_heard_ms
    }

    pub fn targets_per_second(&mut self, now_ms: u64) -> usize {
        self.forget_before(now_ms);
        self.targets_at_ms.len()
    }

    pub fn on_message(&mut self, message: &Message, heard_ms: u64, remote: &Remote) {
        self.last_heard_ms = Some(heard_ms);
        if let Message::Targets(targets) = message {
            self.targets_at_ms.push_back(heard_ms);
            self.forget_before(heard_ms);
            self.measure(targets, heard_ms, remote);
        }
    }

    pub fn sample(
        &mut self,
        now_ms: u64,
        gimbal: &Gimbal,
        aimed: &mut Option<(u16, u16)>,
        remote: &Remote,
    ) {
        if !self.link_up(now_ms) {
            self.history.clear();
            return;
        }
        if now_ms < self.next_sample_ms {
            return;
        }
        match gimbal.present_position() {
            Ok(position) => {
                self.history.push(now_ms, position);
                self.failed_reads = 0;
                self.next_sample_ms = now_ms + self.sample_period_ms;
                self.follow(now_ms, position, gimbal, aimed, remote);
            }
            Err(error) => {
                self.failed_reads = self.failed_reads.saturating_add(1);
                if now_ms >= self.next_failure_log_ms {
                    log::warn!("gimbal position read failed: {error}");
                    self.next_failure_log_ms = now_ms + FAILURE_LOG_PERIOD_MS;
                }
                self.next_sample_ms = now_ms
                    + if self.failed_reads >= FAILURES_BEFORE_RETRY_PERIOD {
                        RETRY_PERIOD_MS
                    } else {
                        self.sample_period_ms
                    };
            }
        }
    }

    pub fn tick(&mut self, now_ms: u64, remote: &Remote) {
        if let Some(track) = self.auto_aim.tick(now_ms) {
            log::info!("target lost: #{track}, not seen for a while");
            remote.event(RemoteEvent::TargetLost { track });
        }
    }

    fn measure(&mut self, targets: &Targets, heard_ms: u64, remote: &Remote) {
        let captured_ms = heard_ms.saturating_sub(u64::from(targets.age_ms));
        let at_capture = self.history.at(captured_ms);
        let previous = self.auto_aim.last_box();
        if let Some(track) = self.auto_aim.on_targets(targets, at_capture, heard_ms) {
            let found = targets.people.iter().find(|person| person.track == track);
            log::info!(
                "target lost: #{track}, box jumped or resized from {previous:?} to {found:?} in a {}-person Targets seq {} aged {} ms",
                targets.people.len(),
                targets.seq,
                targets.age_ms
            );
            remote.event(RemoteEvent::TargetLost { track });
        }
    }

    fn follow(
        &mut self,
        now_ms: u64,
        present: (u16, u16),
        gimbal: &Gimbal,
        aimed: &mut Option<(u16, u16)>,
        remote: &Remote,
    ) {
        let Some(step) = self.auto_aim.follow(now_ms, present, gimbal.config()) else {
            return;
        };
        match gimbal.move_to(step.pan, step.tilt, step.pan_speed, step.tilt_speed) {
            Ok(position) => *aimed = Some(position),
            Err(error) => {
                log::warn!("auto-aim move failed: {error}");
                remote.event(RemoteEvent::MoveFailed);
            }
        }
    }

    fn forget_before(&mut self, now_ms: u64) {
        while self
            .targets_at_ms
            .front()
            .is_some_and(|&at_ms| now_ms.saturating_sub(at_ms) >= TARGETS_WINDOW_MS)
        {
            self.targets_at_ms.pop_front();
        }
    }
}
