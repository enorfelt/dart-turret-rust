mod board;
mod camera;
mod console;
mod face;
mod frames;
mod http;
mod link;
mod pipeline;
mod storage;
mod task;
mod wifi;

use std::sync::mpsc;

use esp_idf_svc::hal::peripherals::Peripherals;
use turret_proto::{parse_key, parse_mac};
use vision_core::config::VisionConfig;
use vision_core::people::People;

use crate::board::Board;
use crate::camera::Camera;
use crate::face::PersonDetector;
use crate::pipeline::Vision;
use crate::storage::Storage;

const WIFI_PASSWORD: &str = valid_password(env!(
    "VISION_WIFI_PASSWORD",
    "set VISION_WIFI_PASSWORD to the softAP password (8 to 63 characters) before building"
));

const TURRET_MAC: [u8; 6] = parse_mac(env!(
    "TURRET_MAC",
    "set TURRET_MAC to the turret's Wi-Fi MAC (aa:bb:cc:dd:ee:ff) before building"
));

const DART_LINK_KEY: [u8; 16] = parse_key(env!(
    "DART_LINK_KEY",
    "set DART_LINK_KEY to the ESP-NOW link key (32 hex digits) before building"
));

fn main() {
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();

    if let Err(error) = run() {
        log::error!("vision stopped: {error:#}");
    }
    loop {
        std::thread::park();
    }
}

fn run() -> anyhow::Result<()> {
    let config = VisionConfig::default();
    let peripherals = Peripherals::take()?;
    let board = Board::new(peripherals.pins);

    let camera = Camera::new(board.camera)?;
    let person_detector = PersonDetector::new(config.min_person_score)?;
    let storage = match Storage::mount(peripherals.sdmmc1, board.sd) {
        Ok(storage) => Some(storage),
        Err(error) => {
            log::warn!("no SD card: {error:#}");
            None
        }
    };
    log::info!("face recognition is off, detecting people");

    let wifi = wifi::start_access_point(peripherals.modem, WIFI_PASSWORD)?;
    let link = match link::start(TURRET_MAC, DART_LINK_KEY) {
        Ok(link) => Some(link),
        Err(error) => {
            log::error!("turret link failed, continuing without it: {error:#}");
            None
        }
    };
    let (requests, received) = mpsc::channel();
    let shared = pipeline::start(
        camera,
        Vision {
            person_detector,
            faces: None,
            storage,
            people: People::new(0),
            config,
            link: link.clone(),
        },
        received,
    )?;
    let server = http::start(shared.clone(), requests)?;
    console::start(shared, link)?;
    let internal =
        unsafe { esp_idf_svc::sys::heap_caps_get_free_size(esp_idf_svc::sys::MALLOC_CAP_INTERNAL) };
    log::info!("vision ready, {internal} B internal RAM free; type help");
    std::mem::forget(wifi);
    std::mem::forget(server);
    Ok(())
}

const fn valid_password(password: &str) -> &str {
    let len = password.len();
    assert!(
        len >= 8 && len <= 63,
        "VISION_WIFI_PASSWORD must be 8 to 63 characters"
    );
    password
}
