#![no_std]

use serde::{Deserialize, Serialize};

pub const MAX_MESSAGE_SIZE: usize = 250;
pub const MAX_PEOPLE: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeId {
    Turret,
    Vision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub track: u8,
    pub score: u8,
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Targets {
    pub seq: u16,
    pub age_ms: u16,
    pub width: u16,
    pub height: u16,
    pub people: heapless::Vec<Person, MAX_PEOPLE>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Message {
    Heartbeat { node: NodeId, uptime_ms: u64 },
    Targets(Targets),
    Follow { track: Option<u8> },
}

const fn hex_digit(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => panic!("invalid hex digit"),
    }
}

pub const fn parse_mac(text: &str) -> [u8; 6] {
    let bytes = text.as_bytes();
    assert!(bytes.len() == 17, "MAC must be xx:xx:xx:xx:xx:xx");
    let mut mac = [0u8; 6];
    let mut i = 0;
    while i < 6 {
        if i > 0 {
            assert!(bytes[i * 3 - 1] == b':', "MAC must be xx:xx:xx:xx:xx:xx");
        }
        mac[i] = hex_digit(bytes[i * 3]) << 4 | hex_digit(bytes[i * 3 + 1]);
        i += 1;
    }
    mac
}

pub const fn parse_key(text: &str) -> [u8; 16] {
    let bytes = text.as_bytes();
    assert!(bytes.len() == 32, "key must be 32 hex digits");
    let mut key = [0u8; 16];
    let mut i = 0;
    while i < 16 {
        key[i] = hex_digit(bytes[i * 2]) << 4 | hex_digit(bytes[i * 2 + 1]);
        i += 1;
    }
    key
}

pub fn encode<'a>(message: &Message, buffer: &'a mut [u8]) -> postcard::Result<&'a mut [u8]> {
    postcard::to_slice(message, buffer)
}

pub fn decode(bytes: &[u8]) -> postcard::Result<Message> {
    postcard::from_bytes(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heartbeat_round_trips() {
        let message = Message::Heartbeat {
            node: NodeId::Vision,
            uptime_ms: 123_456_789,
        };
        let mut buffer = [0u8; MAX_MESSAGE_SIZE];

        let encoded = encode(&message, &mut buffer).unwrap();

        assert_eq!(decode(encoded).unwrap(), message);
    }

    #[test]
    fn follow_round_trips_and_keeps_existing_tags() {
        for track in [Some(3), None] {
            let mut buffer = [0u8; MAX_MESSAGE_SIZE];
            let bytes = encode(&Message::Follow { track }, &mut buffer).unwrap();
            assert_eq!(decode(bytes).unwrap(), Message::Follow { track });
        }
        let mut buffer = [0u8; MAX_MESSAGE_SIZE];
        let heartbeat = Message::Heartbeat {
            node: NodeId::Turret,
            uptime_ms: 1,
        };
        assert_eq!(encode(&heartbeat, &mut buffer).unwrap()[0], 0);
        let mut buffer = [0u8; MAX_MESSAGE_SIZE];
        assert_eq!(
            encode(&Message::Follow { track: None }, &mut buffer).unwrap()[0],
            2
        );
    }

    #[test]
    fn encode_fails_when_buffer_is_too_small() {
        let message = Message::Heartbeat {
            node: NodeId::Turret,
            uptime_ms: u64::MAX,
        };
        let mut buffer = [0u8; 2];

        assert!(encode(&message, &mut buffer).is_err());
    }

    #[test]
    fn full_targets_fit_one_esp_now_frame() {
        let person = Person {
            track: 255,
            score: 100,
            x: u16::MAX,
            y: u16::MAX,
            w: u16::MAX,
            h: u16::MAX,
        };
        let people = heapless::Vec::from_slice(&[person; MAX_PEOPLE]).unwrap();
        let message = Message::Targets(Targets {
            seq: u16::MAX,
            age_ms: u16::MAX,
            width: 320,
            height: 240,
            people,
        });
        let mut buffer = [0u8; MAX_MESSAGE_SIZE];

        let encoded = encode(&message, &mut buffer).unwrap();

        assert_eq!(decode(encoded).unwrap(), message);
    }

    #[test]
    fn parses_mac_in_either_case() {
        assert_eq!(
            parse_mac("24:6F:28:aa:bb:0c"),
            [0x24, 0x6f, 0x28, 0xaa, 0xbb, 0x0c]
        );
    }

    #[test]
    fn parses_key() {
        assert_eq!(
            parse_key("000102030405060708090a0b0c0d0e0f"),
            core::array::from_fn(|i| i as u8)
        );
    }

    #[test]
    #[should_panic]
    fn rejects_short_mac() {
        parse_mac("24:6f:28:aa:bb");
    }

    #[test]
    #[should_panic]
    fn rejects_non_hex_key() {
        parse_key("000102030405060708090a0b0c0d0e0g");
    }
}
