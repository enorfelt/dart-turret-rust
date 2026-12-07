use std::ffi::CStr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use esp_idf_svc::hal::cpu::Core;
use esp_idf_svc::hal::delay::FreeRtos;
use esp_idf_svc::hal::task::thread::{MallocCap, ThreadSpawnConfiguration};
use turret_proto::{Person, MAX_PEOPLE};
use vision_core::config::VisionConfig;
use vision_core::enroll::{EnrollError, Enrollment, Step, Target};
use vision_core::fast::{FastTracker, Outcome, ReportedTrack, State};
use vision_core::gallery::best_matches;
use vision_core::luma::Luma;
use vision_core::people::{People, PeopleError, Role, MAX_NAME};
use vision_core::rect::Rect;
use vision_core::schedule::next_to_recognize;
use vision_core::stream::{
    encode_header, frame_header_len, BoxKind, StreamBox, StreamHeader, FLAG_ENROLLING,
    FLAG_RECOGNITION, MAX_STREAM_BOXES,
};
use vision_core::track::{Track, Tracker, MAX_TRACKS};

use crate::camera::Camera;
use crate::face::{
    Detection, Detector, Embedder, Image, PersonDetection, PersonDetector, MAX_FACES,
};
use crate::frames::{EncodeJob, Frames};
use crate::link::Link;
use crate::storage::Storage;

pub enum Request {
    Enroll { name: String, role: Role },
    AddSample { id: u16 },
    Remove { id: u16 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnrollStatus {
    Idle,
    Running,
    Done { id: u16 },
    Failed { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonSummary {
    pub id: u16,
    pub name: String,
    pub role: Role,
    pub samples: usize,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Stats {
    pub fps: f32,
    pub camera_fps: f32,
    pub frame_age_ms: u32,
    pub aim_hz: f32,
    pub match_us: u32,
    pub fast_state: State,
    pub last_correction: Option<(i16, i16)>,
    pub tracked: Option<Rect>,
    pub tracked_at: Option<Instant>,
    pub capture_ms: u32,
    pub encode_ms: u32,
    pub detect_ms: u32,
    pub recognize_send_ms: u32,
    pub detections: usize,
    pub tracks: usize,
    pub luma: u8,
    pub jpeg_bytes: usize,
}

pub struct Shared {
    frame: Mutex<(u32, Option<Arc<Vec<u8>>>)>,
    frame_ready: Condvar,
    pub people: Mutex<Vec<PersonSummary>>,
    pub enroll: Mutex<EnrollStatus>,
    pub stats: Mutex<Stats>,
    pub boxes: Mutex<heapless::Vec<(u8, Rect, u8), MAX_TRACKS>>,
    pub card: bool,
    viewers: AtomicUsize,
}

impl Shared {
    pub fn next_frame(&self, after: u32, timeout: Duration) -> Option<(u32, Arc<Vec<u8>>)> {
        let guard = self.frame.lock().unwrap();
        let (guard, _) = self
            .frame_ready
            .wait_timeout_while(guard, timeout, |(seq, _)| *seq == after)
            .unwrap();
        guard.1.clone().map(|frame| (guard.0, frame))
    }

    pub fn viewers(&self) -> usize {
        self.viewers.load(Ordering::Relaxed)
    }

    pub fn set_viewers(&self, viewers: usize) {
        self.viewers.store(viewers, Ordering::Relaxed);
    }

    fn publish(&self, frame: Vec<u8>) {
        let mut guard = self.frame.lock().unwrap();
        guard.0 = guard.0.wrapping_add(1);
        guard.1 = Some(Arc::new(frame));
        self.frame_ready.notify_all();
    }
}

pub struct Faces {
    pub detector: Detector,
    pub embedder: Embedder,
}

pub struct Vision {
    pub person_detector: PersonDetector,
    pub faces: Option<Faces>,
    pub storage: Option<Storage>,
    pub people: People,
    pub config: VisionConfig,
    pub link: Option<Link>,
}

const STACK_SIZE: usize = 24 * 1024;
const CAMERA_STACK_SIZE: usize = 8 * 1024;
const ENCODE_STACK_SIZE: usize = 16 * 1024;
const CAMERA_PRIORITY: u8 = 8;
const VISION_PRIORITY: u8 = 5;
const ENCODE_PRIORITY: u8 = 4;
const JPEG_QUALITY: u8 = 70;
const FPS_WEIGHT: f32 = 0.1;

pub fn start(
    camera: Camera,
    vision: Vision,
    requests: Receiver<Request>,
) -> anyhow::Result<Arc<Shared>> {
    let shared = Arc::new(Shared {
        frame: Mutex::new((0, None)),
        frame_ready: Condvar::new(),
        people: Mutex::new(summarize(&vision.people)),
        enroll: Mutex::new(EnrollStatus::Idle),
        stats: Mutex::new(Stats::default()),
        boxes: Mutex::default(),
        card: vision.storage.is_some(),
        viewers: AtomicUsize::new(0),
    });
    let frames = Arc::new(Frames::new());
    let (report_sender, reports) = mpsc::channel();
    let camera_link = vision.link.clone();
    let config = vision.config;

    let (worker, worker_frames) = (shared.clone(), frames.clone());
    spawn(
        c"vision",
        Core::Core1,
        VISION_PRIORITY,
        STACK_SIZE,
        false,
        move || Pipeline::new(vision, worker, worker_frames, report_sender).run(requests),
    )?;
    let (encoder, encoder_frames) = (shared.clone(), frames.clone());
    spawn(
        c"encode",
        Core::Core0,
        ENCODE_PRIORITY,
        ENCODE_STACK_SIZE,
        true,
        move || run_encode(&encoder, &encoder_frames),
    )?;
    let grabber = shared.clone();
    spawn(
        c"camera",
        Core::Core0,
        CAMERA_PRIORITY,
        CAMERA_STACK_SIZE,
        true,
        move || {
            Grabber {
                camera,
                link: camera_link,
                reports,
                config,
                tracker: FastTracker::new(),
                luma: Luma::default(),
                detecting: Vec::new(),
                last_frame: None,
                last_sent: None,
                last_state: State::Off,
            }
            .run(&grabber, &frames)
        },
    )?;
    Ok(shared)
}

fn spawn(
    name: &'static CStr,
    core: Core,
    priority: u8,
    stack_size: usize,
    psram_stack: bool,
    run: impl FnOnce() + Send + 'static,
) -> anyhow::Result<()> {
    let defaults = ThreadSpawnConfiguration::default();
    ThreadSpawnConfiguration {
        name: Some(name),
        stack_size,
        priority,
        pin_to_core: Some(core),
        stack_alloc_caps: if psram_stack {
            MallocCap::Spiram | MallocCap::Cap8bit
        } else {
            defaults.stack_alloc_caps
        },
        ..defaults
    }
    .set()?;
    let spawned = thread::Builder::new().stack_size(stack_size).spawn(run);
    ThreadSpawnConfiguration::default().set()?;
    spawned?;
    Ok(())
}

fn average(previous: f32, rate: f32) -> f32 {
    if previous == 0.0 {
        rate
    } else {
        previous + FPS_WEIGHT * (rate - previous)
    }
}

pub struct DetectionReport {
    captured_us: i64,
    tracks: heapless::Vec<ReportedTrack, MAX_TRACKS>,
}

const DETECTING_FRAMES: usize = 4;
// While the fast tracker reports the followed person, their older, jumpier detection box would only trip the turret's jump check.
const FOLLOWED_FRESH: Duration = Duration::from_millis(300);

struct Grabber {
    camera: Camera,
    link: Option<Link>,
    reports: Receiver<DetectionReport>,
    config: VisionConfig,
    tracker: FastTracker,
    luma: Luma,
    detecting: Vec<(i64, Luma)>,
    last_frame: Option<Instant>,
    last_sent: Option<Instant>,
    last_state: State,
}

impl Grabber {
    fn run(mut self, shared: &Shared, frames: &Frames) {
        loop {
            let Some(frame) = self.camera.capture() else {
                log::warn!("vision frame: no camera frame");
                thread::sleep(Duration::from_millis(100));
                continue;
            };
            let (width, height) = (frame.width(), frame.height());
            let captured_us = frame.timestamp_us();
            self.luma
                .fill_half_from_rgb565be(frame.pixels(), width, height);
            let mut handed_over = false;
            if let Some(mut image) = frames.pool.get() {
                image.copy_from(&frame);
                if let Some(replaced) = frames.detect.put(image) {
                    frames.pool.give(replaced);
                }
                handed_over = true;
            }
            drop(frame);
            if handed_over {
                self.remember_detecting(captured_us);
            }
            self.tracker
                .select(self.link.as_ref().and_then(Link::follow));
            self.note_state("turret selection");
            self.apply_reports(shared);
            self.follow(captured_us, width, height, shared);
            self.note_state("no match for several frames");
            self.count_frame(shared);
        }
    }

    fn remember_detecting(&mut self, captured_us: i64) {
        let mut luma = if self.detecting.len() == DETECTING_FRAMES {
            self.detecting.remove(0).1
        } else {
            Luma::default()
        };
        luma.clone_from(&self.luma);
        self.detecting.push((captured_us, luma));
    }

    fn apply_reports(&mut self, shared: &Shared) {
        while let Ok(report) = self.reports.try_recv() {
            let Some((_, frame)) = self
                .detecting
                .iter()
                .find(|(captured_us, _)| *captured_us == report.captured_us)
            else {
                continue;
            };
            let outcome =
                self.tracker
                    .on_detection(&report.tracks, frame, report.captured_us, &self.config);
            if let Outcome::Corrected { dx, dy } = outcome {
                shared.stats.lock().unwrap().last_correction = Some((dx, dy));
            }
            self.note_state(&format!("detection: {outcome:?}"));
        }
    }

    fn follow(&mut self, captured_us: i64, width: u16, height: u16, shared: &Shared) {
        let mut stats = shared.stats.lock().unwrap();
        stats.fast_state = self.tracker.state();
        let (Some(link), Some(track)) = (&self.link, self.tracker.following()) else {
            stats.aim_hz = 0.0;
            return;
        };
        drop(stats);
        let start = Instant::now();
        let found = self.tracker.track(&self.luma, captured_us, &self.config);
        let match_us = start.elapsed().as_micros() as u32;
        let mut stats = shared.stats.lock().unwrap();
        stats.match_us = match_us;
        stats.fast_state = self.tracker.state();
        let Some(rect) = found else {
            return;
        };
        stats.tracked = Some(rect);
        stats.tracked_at = Some(Instant::now());
        let now = Instant::now();
        if let Some(last) = self.last_sent.replace(now) {
            let rate = 1000.0 / (now.duration_since(last).as_millis().max(1) as f32);
            stats.aim_hz = average(stats.aim_hz, rate);
        }
        drop(stats);
        let people =
            heapless::Vec::from_iter([person(track, self.tracker.score(), rect, width, height)]);
        if let Err(error) = link.send_targets(people, width, height, captured_us) {
            log::warn!("sending tracked target: {error:#}");
        }
    }

    fn note_state(&mut self, cause: &str) {
        let state = self.tracker.state();
        if state != self.last_state {
            log::info!("fast tracker {:?} -> {state:?} ({cause})", self.last_state);
            self.last_state = state;
        }
    }

    fn count_frame(&mut self, shared: &Shared) {
        let now = Instant::now();
        if let Some(last) = self.last_frame.replace(now) {
            let rate = 1000.0 / (now.duration_since(last).as_millis().max(1) as f32);
            let mut stats = shared.stats.lock().unwrap();
            stats.camera_fps = average(stats.camera_fps, rate);
        }
    }
}

fn run_encode(shared: &Shared, frames: &Frames) {
    let mut seq = 0u16;
    loop {
        let job = frames.encode.take();
        let start = Instant::now();
        match job.image.encode_jpeg(JPEG_QUALITY) {
            Ok(jpeg) => {
                seq = seq.wrapping_add(1);
                shared.publish(stream_message(&job, seq, &jpeg));
                let mut stats = shared.stats.lock().unwrap();
                stats.encode_ms = start.elapsed().as_millis() as u32;
                stats.jpeg_bytes = jpeg.len();
            }
            Err(error) => log::warn!("encoding the stream frame: {error:#}"),
        }
        frames.pool.give(job.image);
    }
}

fn stream_message(job: &EncodeJob, seq: u16, jpeg: &[u8]) -> Vec<u8> {
    let header = StreamHeader {
        flags: job.flags,
        seq,
        width: job.image.width(),
        height: job.image.height(),
    };
    let mut message = vec![0; frame_header_len(job.boxes.len()) + jpeg.len()];
    let len = encode_header(&header, &job.boxes, &mut message);
    message[len..].copy_from_slice(jpeg);
    message
}

struct Pipeline {
    vision: Vision,
    shared: Arc<Shared>,
    tracker: Tracker,
    enrollment: Option<Enrollment>,
    embedding: Vec<f32>,
    person_scores: heapless::Vec<u8, MAX_FACES>,
    frames: Arc<Frames>,
    last_detected: Option<Instant>,
    boot: Instant,
    reports: Sender<DetectionReport>,
}

impl Pipeline {
    fn new(
        vision: Vision,
        shared: Arc<Shared>,
        frames: Arc<Frames>,
        reports: Sender<DetectionReport>,
    ) -> Self {
        let embedding = match &vision.faces {
            Some(faces) => vec![0.0; faces.embedder.len()],
            None => Vec::new(),
        };
        Self {
            vision,
            shared,
            tracker: Tracker::default(),
            enrollment: None,
            embedding,
            person_scores: heapless::Vec::new(),
            frames,
            last_detected: None,
            boot: Instant::now(),
            reports,
        }
    }

    fn now_ms(&self) -> u32 {
        self.boot.elapsed().as_millis() as u32
    }

    fn run(mut self, requests: Receiver<Request>) {
        loop {
            loop {
                match requests.try_recv() {
                    Ok(request) => self.handle(request),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            if let Err(error) = self.frame() {
                log::warn!("vision frame: {error:#}");
                thread::sleep(Duration::from_millis(100));
            }
            // Lets core 1's idle task run, which feeds the task watchdog.
            FreeRtos::delay_ms(1);
        }
    }

    fn handle(&mut self, request: Request) {
        if self.vision.faces.is_none() && !matches!(request, Request::Remove { .. }) {
            return self.fail("recognition is off");
        }
        let target = match request {
            Request::Enroll { name, role } => {
                match heapless::String::<MAX_NAME>::try_from(name.trim()) {
                    Ok(name) if !name.is_empty() => Target::New { name, role },
                    _ => return self.fail("name must be 1 to 24 characters"),
                }
            }
            Request::AddSample { id } if self.vision.people.get(id).is_none() => {
                return self.fail("no such person")
            }
            Request::AddSample { id } => Target::Existing(id),
            Request::Remove { id } => return self.remove(id),
        };
        if self.vision.storage.is_none() {
            return self.fail("no SD card");
        }
        if self.enrollment.is_some() {
            return self.fail("an enrollment is already running");
        }
        self.enrollment = Some(Enrollment::new(target, self.now_ms()));
        *self.shared.enroll.lock().unwrap() = EnrollStatus::Running;
    }

    fn remove(&mut self, id: u16) {
        let Some(storage) = &self.vision.storage else {
            return;
        };
        if self.vision.people.remove(id).is_err() {
            return;
        }
        if let Err(error) = storage.save_people(&self.vision.people) {
            log::error!("saving people: {error:#}");
        }
        storage.remove_snapshot(id);
        self.tracker = Tracker::default();
        self.publish_people();
    }

    fn fail(&mut self, reason: &str) {
        log::warn!("enrollment failed: {reason}");
        self.enrollment = None;
        *self.shared.enroll.lock().unwrap() = EnrollStatus::Failed {
            reason: reason.into(),
        };
    }

    fn frame(&mut self) -> anyhow::Result<()> {
        let waiting = Instant::now();
        let image = self.frames.detect.take();
        let waited = waiting.elapsed();
        let age_us = unsafe { esp_idf_svc::sys::esp_timer_get_time() } - image.captured_us();
        self.shared.stats.lock().unwrap().frame_age_ms = (age_us / 1000).max(0) as u32;
        let result = self.process(&image, Instant::now(), waited);
        self.hand_over(image);
        result
    }

    fn process(&mut self, image: &Image, start: Instant, waited: Duration) -> anyhow::Result<()> {
        let (detections, detected) = match self.vision.faces.take() {
            Some(mut faces) => {
                let result = self.recognize(&mut faces, image, start);
                self.vision.faces = Some(faces);
                result?
            }
            None => self.track_people(image, start),
        };
        let sent = start.elapsed();
        self.record(waited, detected, sent, detections);
        self.shared.stats.lock().unwrap().luma = image.mean_luma();
        Ok(())
    }

    fn hand_over(&mut self, image: Image) {
        if self.shared.viewers() == 0 {
            self.frames.pool.give(image);
            return;
        }
        let (boxes, flags) = self.stream_boxes();
        if let Some(replaced) = self.frames.encode.put(EncodeJob {
            image,
            boxes,
            flags,
        }) {
            self.frames.pool.give(replaced.image);
        }
    }

    fn track_people(&mut self, image: &Image, start: Instant) -> (usize, Duration) {
        let config = self.vision.config;
        let people: heapless::Vec<PersonDetection, MAX_FACES> = self
            .vision
            .person_detector
            .detect(image)
            .into_iter()
            .filter(|person| person.score >= config.min_person_score)
            .collect();
        let rects: heapless::Vec<Rect, MAX_FACES> =
            people.iter().map(PersonDetection::rect).collect();
        self.tracker.update(&rects, &config);
        self.person_scores = people.iter().map(|person| percent(person.score)).collect();
        let detected = start.elapsed();
        self.send_targets(image);
        self.report(image);
        (people.len(), detected)
    }

    fn send_targets(&mut self, image: &Image) {
        let Some(link) = &self.vision.link else {
            return;
        };
        let followed = {
            let stats = self.shared.stats.lock().unwrap();
            match stats.fast_state {
                State::Following(track)
                    if stats
                        .tracked_at
                        .is_some_and(|at| at.elapsed() <= FOLLOWED_FRESH) =>
                {
                    Some(track)
                }
                _ => None,
            }
        };
        let people = self
            .tracker
            .tracks()
            .iter()
            .filter(|track| Some(track.id) != followed)
            .filter_map(|track| {
                let score = self.person_scores[track.detection?];
                Some(person(
                    track.id,
                    score,
                    track.rect,
                    image.width(),
                    image.height(),
                ))
            })
            .take(MAX_PEOPLE)
            .collect();
        if let Err(error) =
            link.send_targets(people, image.width(), image.height(), image.captured_us())
        {
            log::warn!("sending targets: {error:#}");
        }
    }

    fn report(&self, image: &Image) {
        let tracks = self
            .tracker
            .tracks()
            .iter()
            .map(|track| ReportedTrack {
                id: track.id,
                rect: track.rect,
                detected: track.detection.is_some(),
                score: track
                    .detection
                    .and_then(|d| self.person_scores.get(d).copied())
                    .unwrap_or(0),
            })
            .collect();
        let _ = self.reports.send(DetectionReport {
            captured_us: image.captured_us(),
            tracks,
        });
    }

    fn recognize(
        &mut self,
        faces: &mut Faces,
        image: &Image,
        start: Instant,
    ) -> anyhow::Result<(usize, Duration)> {
        let config = self.vision.config;
        let detections: heapless::Vec<Detection, MAX_FACES> = faces
            .detector
            .detect(image)
            .into_iter()
            .filter(|face| face.score >= config.min_face_score)
            .collect();
        let rects: heapless::Vec<Rect, MAX_FACES> =
            detections.iter().map(Detection::rect).collect();
        self.tracker.update(&rects, &config);
        let detected = start.elapsed();

        let now = self.now_ms();
        if self.enrollment.is_some() {
            self.enroll_step(&mut faces.embedder, image, &detections, now)?;
        } else if !self.vision.people.is_empty() {
            if let Some(index) = next_to_recognize(self.tracker.tracks(), now, &config) {
                let track = &mut self.tracker.tracks_mut()[index];
                let face = &detections[track.detection.expect("scheduled tracks are detected")];
                faces.embedder.embed(image, face, &mut self.embedding)?;
                let matches = best_matches(&self.vision.people, &self.embedding);
                track.identity.observe(&matches, &config);
                track.recognized_ms = Some(now);
            }
        }
        Ok((detections.len(), detected))
    }

    fn enroll_step(
        &mut self,
        embedder: &mut Embedder,
        image: &Image,
        faces: &[Detection],
        now: u32,
    ) -> anyhow::Result<()> {
        let config = self.vision.config;
        let Some(enrollment) = &mut self.enrollment else {
            return Ok(());
        };
        match enrollment.step(faces.len(), now, &config) {
            Ok(Step::Wait) => Ok(()),
            Err(error) => {
                self.fail(describe(error, &self.vision.people).as_str());
                Ok(())
            }
            Ok(Step::Embed) => {
                embedder.embed(image, &faces[0], &mut self.embedding)?;
                let matches = best_matches(&self.vision.people, &self.embedding);
                match enrollment.add(self.embedding.clone(), &matches, &config) {
                    Ok(None) => Ok(()),
                    Ok(Some(samples)) => {
                        let target = enrollment.target.clone();
                        self.enrollment = None;
                        match self.commit(target, samples, image) {
                            Ok(id) => {
                                *self.shared.enroll.lock().unwrap() = EnrollStatus::Done { id };
                                self.publish_people();
                            }
                            Err(error) => self.fail(&format!("{error:#}")),
                        }
                        Ok(())
                    }
                    Err(error) => {
                        self.fail(describe(error, &self.vision.people).as_str());
                        Ok(())
                    }
                }
            }
        }
    }

    fn commit(
        &mut self,
        target: Target,
        samples: Vec<Vec<f32>>,
        image: &Image,
    ) -> anyhow::Result<u16> {
        let storage = self
            .vision
            .storage
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("no SD card"))?;
        let people = &mut self.vision.people;
        let mut samples = samples.into_iter();
        let id = match target {
            Target::New { name, role } => {
                let first = samples.next().expect("enrollment yields samples");
                people.add(&name, role, first).map_err(people_error)?
            }
            Target::Existing(id) => id,
        };
        for sample in samples {
            people.add_sample(id, sample).map_err(people_error)?;
        }
        storage.save_people(people)?;
        storage.save_snapshot(id, &image.encode_jpeg(JPEG_QUALITY)?)?;
        log::info!("enrolled person {id}");
        Ok(id)
    }

    fn stream_boxes(&self) -> (heapless::Vec<StreamBox, MAX_STREAM_BOXES>, u8) {
        let boxes = self
            .tracker
            .tracks()
            .iter()
            .filter(|track| track.detection.is_some())
            .map(|track| self.stream_box(track))
            .collect();
        let mut flags = 0;
        if self.vision.storage.is_some() && !self.vision.people.is_empty() {
            flags |= FLAG_RECOGNITION;
        }
        if self.enrollment.is_some() {
            flags |= FLAG_ENROLLING;
        }
        (boxes, flags)
    }

    fn stream_box(&self, track: &Track) -> StreamBox {
        let (kind, confidence) = match (&self.vision.faces, track.detection) {
            (None, Some(detection)) => (BoxKind::Person, self.person_scores[detection]),
            _ => (
                BoxKind::Face(track.identity.class()),
                track.identity.confidence_percent(),
            ),
        };
        StreamBox {
            track: track.id,
            kind,
            confidence,
            rect: track.rect,
        }
    }

    fn record(&mut self, waited: Duration, detected: Duration, sent: Duration, detections: usize) {
        let ms = |d: Duration| d.as_millis() as u32;
        let now = Instant::now();
        let mut stats = self.shared.stats.lock().unwrap();
        if let Some(last) = self.last_detected.replace(now) {
            let rate = 1000.0 / (now.duration_since(last).as_millis().max(1) as f32);
            stats.fps = average(stats.fps, rate);
        }
        stats.capture_ms = ms(waited);
        stats.detect_ms = ms(detected);
        stats.recognize_send_ms = ms(sent - detected);
        stats.detections = detections;
        stats.tracks = self.tracker.tracks().len();
        drop(stats);
        *self.shared.boxes.lock().unwrap() = self
            .tracker
            .tracks()
            .iter()
            .filter_map(|track| {
                let score = self.person_scores.get(track.detection?).copied();
                Some((track.id, track.rect, score.unwrap_or(0)))
            })
            .collect();
    }

    fn publish_people(&self) {
        *self.shared.people.lock().unwrap() = summarize(&self.vision.people);
    }
}

fn person(track: u8, score: u8, rect: Rect, width: u16, height: u16) -> Person {
    let clamp = |value: i16, max: u16| i32::from(value).clamp(0, i32::from(max)) as u16;
    let (x0, x1) = (clamp(rect.x0, width), clamp(rect.x1, width));
    let (y0, y1) = (clamp(rect.y0, height), clamp(rect.y1, height));
    Person {
        track,
        score,
        x: x0,
        y: y0,
        w: x1.saturating_sub(x0),
        h: y1.saturating_sub(y0),
    }
}

fn percent(score: f32) -> u8 {
    (score * 100.0).round().clamp(0.0, 100.0) as u8
}

fn summarize(people: &People) -> Vec<PersonSummary> {
    people
        .iter()
        .map(|person| PersonSummary {
            id: person.id,
            name: person.name.as_str().into(),
            role: person.role,
            samples: person.samples.len(),
        })
        .collect()
}

fn describe(error: EnrollError, people: &People) -> String {
    match error {
        EnrollError::Timeout => "no single face in view, try again".into(),
        EnrollError::AlreadyEnrolled(id) => match people.get(id) {
            Some(person) => format!("already enrolled as {}", person.name),
            None => "already enrolled".into(),
        },
        EnrollError::DifferentPerson => "that face does not match this person".into(),
    }
}

fn people_error(error: PeopleError) -> anyhow::Error {
    anyhow::anyhow!(match error {
        PeopleError::Full => "the people list is full",
        PeopleError::InvalidName => "name must be 1 to 24 characters",
        PeopleError::UnknownPerson => "no such person",
        PeopleError::SamplesFull => "this person has the maximum number of samples",
        PeopleError::WrongEmbeddingLength => "face model mismatch",
        PeopleError::Corrupt => "people file is corrupt",
    })
}
