use std::sync::atomic::{AtomicU16, AtomicU32, AtomicU8, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use esp_idf_svc::espnow::{EspNow, PeerInfo};
use esp_idf_svc::sys::{esp, esp_timer_get_time, esp_wifi_get_mac, wifi_interface_t_WIFI_IF_AP};
use turret_proto::{
    decode, encode, Message, NodeId, Person, Targets, MAX_MESSAGE_SIZE, MAX_PEOPLE,
};

use crate::task;
use crate::wifi;

const HEARTBEAT_PERIOD: Duration = Duration::from_millis(500);
const NEVER: u32 = 0;
const NO_TRACK: u8 = u8::MAX;
const FOLLOW_TIMEOUT_MS: u32 = 1_500;

#[derive(Clone)]
pub struct Link {
    espnow: Arc<EspNow<'static>>,
    peer: [u8; 6],
    turret_heard_ms: Arc<AtomicU32>,
    follow_track: Arc<AtomicU8>,
    follow_heard_ms: Arc<AtomicU32>,
    targets_seq: Arc<AtomicU16>,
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
    let follow_track = Arc::new(AtomicU8::new(NO_TRACK));
    let follow_heard_ms = Arc::new(AtomicU32::new(NEVER));
    let (heard, track_slot, track_heard) = (
        turret_heard_ms.clone(),
        follow_track.clone(),
        follow_heard_ms.clone(),
    );
    espnow.register_recv_cb(move |info, data| {
        if *info.src_addr != peer {
            return;
        }
        match decode(data) {
            Ok(Message::Heartbeat {
                node: NodeId::Turret,
                ..
            }) => heard.store(now_ms().max(1), Ordering::Relaxed),
            Ok(Message::Follow { track }) => {
                let now = now_ms().max(1);
                heard.store(now, Ordering::Relaxed);
                track_slot.store(track.unwrap_or(NO_TRACK), Ordering::Relaxed);
                track_heard.store(now, Ordering::Relaxed);
            }
            _ => {}
        }
    })?;
    let link = Link {
        espnow: Arc::new(espnow),
        peer,
        turret_heard_ms,
        follow_track,
        follow_heard_ms,
        targets_seq: Arc::new(AtomicU16::new(0)),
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

    pub fn send_targets(
        &self,
        people: heapless::Vec<Person, MAX_PEOPLE>,
        width: u16,
        height: u16,
        captured_us: i64,
    ) -> anyhow::Result<()> {
        let seq = self
            .targets_seq
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        let age_us = unsafe { esp_timer_get_time() } - captured_us;
        self.send(&Message::Targets(Targets {
            seq,
            age_ms: (age_us / 1000).clamp(0, i64::from(u16::MAX)) as u16,
            width,
            height,
            people,
        }))
    }

    pub fn follow(&self) -> Option<u8> {
        let heard = self.follow_heard_ms.load(Ordering::Relaxed);
        if heard == NEVER || now_ms().wrapping_sub(heard) > FOLLOW_TIMEOUT_MS {
            return None;
        }
        Some(self.follow_track.load(Ordering::Relaxed)).filter(|&track| track != NO_TRACK)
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
