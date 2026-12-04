mod actuators;
mod battery;
mod ble;
mod board;
mod console;
mod gimbal;
mod light_gate;
mod link;
mod tracking;
mod turret;

use std::sync::atomic::AtomicU8;
use std::sync::{mpsc, Arc};

use esp_idf_svc::hal::gpio::{PinDriver, Pull};
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use turret_core::config::TurretConfig;
use turret_proto::{parse_key, parse_mac};

use crate::actuators::{ActuatorPins, Actuators};
use crate::battery::BatteryMonitor;
use crate::board::Board;
use crate::gimbal::Gimbal;
use crate::light_gate::LightGate;
use crate::turret::Turret;

const PASSKEY: u32 = parse_passkey(env!(
    "TURRET_BLE_PASSKEY",
    "set TURRET_BLE_PASSKEY to the 6-digit BLE pairing passkey before building"
));

const VISION_MAC: [u8; 6] = parse_mac(env!(
    "VISION_MAC",
    "set VISION_MAC to the vision node's softAP MAC (aa:bb:cc:dd:ee:ff) before building"
));

const DART_LINK_KEY: [u8; 16] = parse_key(env!(
    "DART_LINK_KEY",
    "set DART_LINK_KEY to the ESP-NOW link key (32 hex digits) before building"
));

fn main() -> anyhow::Result<()> {
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();

    let config = TurretConfig::default();
    let peripherals = Peripherals::take()?;
    let _nvs = EspDefaultNvsPartition::take()?;
    let board = Board::new(peripherals.pins);

    let actuators = Actuators::new(
        peripherals.ledc,
        ActuatorPins {
            esc_left: board.esc_left,
            esc_right: board.esc_right,
            pusher: board.pusher,
        },
        config,
    )?;
    let gimbal = Gimbal::new(
        peripherals.uart1,
        board.servo_tx,
        board.servo_rx,
        config.gimbal,
    )?;
    let light_gate = LightGate::new(board.light_gate)?;
    let arm_switch = PinDriver::input(board.arm_switch, Pull::Up)?;
    let battery = BatteryMonitor::new(peripherals.adc1, board.battery, config.battery)?;

    let (inputs, received) = mpsc::channel();
    let (wifi_modem, bluetooth_modem) = peripherals.modem.split();
    let remote = ble::start(bluetooth_modem, inputs.clone(), PASSKEY)?;
    let selected = Arc::new(AtomicU8::new(u8::MAX));
    if let Err(error) = link::start(
        wifi_modem,
        inputs.clone(),
        selected.clone(),
        VISION_MAC,
        DART_LINK_KEY,
    ) {
        log::error!("vision link failed, continuing without it: {error:#}");
    }
    console::start(inputs)?;

    Turret {
        actuators,
        gimbal,
        light_gate,
        arm_switch,
        battery,
        remote,
        config,
        selected,
    }
    .run(received)
}

const fn parse_passkey(digits: &str) -> u32 {
    let digits = digits.as_bytes();
    assert!(digits.len() == 6, "TURRET_BLE_PASSKEY must be 6 digits");
    let mut passkey = 0;
    let mut i = 0;
    while i < digits.len() {
        assert!(
            digits[i].is_ascii_digit(),
            "TURRET_BLE_PASSKEY must be 6 digits"
        );
        passkey = passkey * 10 + (digits[i] - b'0') as u32;
        i += 1;
    }
    passkey
}
