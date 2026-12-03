use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use esp_idf_svc::espnow::{EspNow, PeerInfo};
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::modem::WifiModem;
use esp_idf_svc::sys::{
    esp, esp_timer_get_time, esp_wifi_set_channel, wifi_interface_t_WIFI_IF_STA,
    wifi_second_chan_t_WIFI_SECOND_CHAN_NONE,
};
use esp_idf_svc::wifi::{ClientConfiguration, Configuration, WifiDeviceId, WifiDriver};
use turret_proto::{decode, encode, Message, NodeId, MAX_MESSAGE_SIZE};

use crate::turret::Input;

const CHANNEL: u8 = 1;
const HEARTBEAT_PERIOD: Duration = Duration::from_millis(500);

pub fn start(
    modem: WifiModem<'static>,
    inputs: Sender<Input>,
    peer: [u8; 6],
    key: [u8; 16],
) -> anyhow::Result<()> {
    let mut wifi = WifiDriver::new(modem, EspSystemEventLoop::take()?, None)?;
    wifi.set_configuration(&Configuration::Client(ClientConfiguration::default()))?;
    wifi.start()?;
    esp!(unsafe { esp_wifi_set_channel(CHANNEL, wifi_second_chan_t_WIFI_SECOND_CHAN_NONE) })?;
    log::info!(
        "ESP-NOW on station MAC {} (the vision node's TURRET_MAC), peer VISION_MAC {}",
        format_mac(&wifi.get_mac(WifiDeviceId::Sta)?),
        format_mac(&peer)
    );

    let espnow = EspNow::take()?;
    espnow.add_peer(PeerInfo {
        peer_addr: peer,
        lmk: key,
        channel: CHANNEL,
        ifidx: wifi_interface_t_WIFI_IF_STA,
        encrypt: true,
        ..Default::default()
    })?;
    espnow.register_recv_cb(move |info, data| {
        if *info.src_addr != peer {
            return;
        }
        if let Ok(message) = decode(data) {
            let _ = inputs.send(Input::Vision {
                message,
                at: Instant::now(),
            });
        }
    })?;

    thread::Builder::new()
        .name("heartbeat".into())
        .stack_size(4 * 1024)
        .spawn(move || {
            let _wifi = wifi;
            let mut buffer = [0u8; MAX_MESSAGE_SIZE];
            loop {
                let heartbeat = Message::Heartbeat {
                    node: NodeId::Turret,
                    uptime_ms: uptime_ms(),
                };
                match encode(&heartbeat, &mut buffer) {
                    Ok(bytes) => {
                        if let Err(error) = espnow.send(peer, bytes) {
                            log::warn!("heartbeat: {error}");
                        }
                    }
                    Err(error) => log::warn!("encoding heartbeat: {error}"),
                }
                thread::sleep(HEARTBEAT_PERIOD);
            }
        })?;
    Ok(())
}

fn uptime_ms() -> u64 {
    (unsafe { esp_timer_get_time() } / 1000) as u64
}

fn format_mac(mac: &[u8; 6]) -> String {
    let [a, b, c, d, e, f] = mac;
    format!("{a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{f:02x}")
}
