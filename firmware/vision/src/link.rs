use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use esp_idf_svc::espnow::{EspNow, PeerInfo};
use esp_idf_svc::sys::{esp, esp_timer_get_time, esp_wifi_get_mac, wifi_interface_t_WIFI_IF_AP};
use turret_proto::{decode, encode, Message, NodeId, MAX_MESSAGE_SIZE};

use crate::task;
use crate::wifi;

const HEARTBEAT_PERIOD: Duration = Duration::from_millis(500);
const NEVER: u32 = 0;

#[derive(Clone)]
pub struct Link {
    espnow: Arc<EspNow<'static>>,
    peer: [u8; 6],
    turret_heard_ms: Arc<AtomicU32>,
}

pub fn start(peer: [u8; 6], key: [u8; 16]) -> anyhow::Result<Link> {
    let mut mac = [0u8; 6];
    esp!(unsafe { esp_wifi_get_mac(wifi_interface_t_WIFI_IF_AP, mac.as_mut_ptr()) })?;
    log::info!(
        "ESP-NOW on softAP MAC {} (the turret's VISION_MAC), peer TURRET_MAC {}",
        format_mac(&mac),
        format_mac(&peer)
    );
    let espnow = EspNow::take()?;
    espnow.add_peer(PeerInfo {
        peer_addr: peer,
        lmk: key,
        channel: wifi::CHANNEL,
        ifidx: wifi_interface_t_WIFI_IF_AP,
        encrypt: true,
        ..Default::default()
    })?;
    let turret_heard_ms = Arc::new(AtomicU32::new(NEVER));
    let heard = turret_heard_ms.clone();
    espnow.register_recv_cb(move |info, data| {
        if *info.src_addr != peer {
            return;
        }
        if let Ok(Message::Heartbeat {
            node: NodeId::Turret,
            ..
        }) = decode(data)
        {
            heard.store(now_ms().max(1), Ordering::Relaxed);
        }
    })?;
    let link = Link {
        espnow: Arc::new(espnow),
        peer,
        turret_heard_ms,
    };
    let heartbeat = link.clone();
    task::spawn_with_psram_stack(c"heartbeat", 4 * 1024, move || loop {
        if let Err(error) = heartbeat.send(&Message::Heartbeat {
            node: NodeId::Vision,
            uptime_ms: uptime_ms(),
        }) {
            log::warn!("heartbeat: {error:#}");
        }
        thread::sleep(HEARTBEAT_PERIOD);
    })?;
    Ok(link)
}

impl Link {
    pub fn send(&self, message: &Message) -> anyhow::Result<()> {
        let mut buffer = [0u8; MAX_MESSAGE_SIZE];
        let bytes = encode(message, &mut buffer)
            .map_err(|error| anyhow::anyhow!("encoding link message: {error}"))?;
        self.espnow.send(self.peer, bytes)?;
        Ok(())
    }

    pub fn turret_heard_ms_ago(&self) -> Option<u32> {
        match self.turret_heard_ms.load(Ordering::Relaxed) {
            NEVER => None,
            heard => Some(now_ms().wrapping_sub(heard)),
        }
    }
}

fn uptime_ms() -> u64 {
    (unsafe { esp_timer_get_time() } / 1000) as u64
}

fn now_ms() -> u32 {
    uptime_ms() as u32
}

fn format_mac(mac: &[u8; 6]) -> String {
    let [a, b, c, d, e, f] = mac;
    format!("{a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{f:02x}")
}
