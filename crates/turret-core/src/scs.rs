use heapless::Vec;

pub const BROADCAST_ID: u8 = 0xFE;
pub const ID: u8 = 5;
pub const GOAL_POSITION: u8 = 42;
pub const LOCK: u8 = 48;
pub const PRESENT_POSITION: u8 = 56;
pub const MAX_PACKET: usize = 16;

const HEADER: [u8; 2] = [0xFF, 0xFF];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Instruction {
    Ping = 0x01,
    Read = 0x02,
    Write = 0x03,
    RegWrite = 0x04,
    Action = 0x05,
}

pub type Packet = Vec<u8, MAX_PACKET>;

pub fn packet(id: u8, instruction: Instruction, params: &[u8]) -> Packet {
    let length = params.len() as u8 + 2;
    let mut packet = Packet::new();
    packet.extend_from_slice(&HEADER).unwrap();
    packet
        .extend_from_slice(&[id, length, instruction as u8])
        .unwrap();
    packet.extend_from_slice(params).unwrap();
    packet.push(checksum(&packet[2..])).unwrap();
    packet
}

pub fn ping(id: u8) -> Packet {
    packet(id, Instruction::Ping, &[])
}

pub fn action() -> Packet {
    packet(BROADCAST_ID, Instruction::Action, &[])
}

pub fn read(id: u8, address: u8, len: u8) -> Packet {
    packet(id, Instruction::Read, &[address, len])
}

pub fn write_byte(id: u8, address: u8, value: u8) -> Packet {
    packet(id, Instruction::Write, &[address, value])
}

pub fn set_id(old: u8, new: u8) -> [Packet; 3] {
    [
        write_byte(old, LOCK, 0),
        write_byte(old, ID, new),
        write_byte(new, LOCK, 1),
    ]
}

pub fn reg_write_position(id: u8, position: u16, time: u16, speed: u16) -> Packet {
    let [p_hi, p_lo] = position.to_be_bytes();
    let [t_hi, t_lo] = time.to_be_bytes();
    let [s_hi, s_lo] = speed.to_be_bytes();
    packet(
        id,
        Instruction::RegWrite,
        &[GOAL_POSITION, p_hi, p_lo, t_hi, t_lo, s_hi, s_lo],
    )
}

fn checksum(bytes: &[u8]) -> u8 {
    !bytes.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte))
}

pub fn strip_echo<'a>(reply: &'a [u8], request: &[u8]) -> &'a [u8] {
    reply.strip_prefix(request).unwrap_or(reply)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub id: u8,
    pub error: u8,
    pub data: Vec<u8, MAX_PACKET>,
}

pub fn position(status: &Status) -> Option<u16> {
    match *status.data.as_slice() {
        [high, low] => Some(u16::from_be_bytes([high, low])),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusError {
    Incomplete,
    BadHeader,
    BadLength,
    BadChecksum,
}

pub fn parse_status(bytes: &[u8]) -> Result<Status, StatusError> {
    let start = bytes
        .windows(2)
        .position(|pair| pair == HEADER)
        .ok_or(StatusError::BadHeader)?;
    let frame = &bytes[start..];
    let [_, _, id, length, ..] = *frame else {
        return Err(StatusError::Incomplete);
    };
    let length = usize::from(length);
    if !(2..=MAX_PACKET).contains(&length) {
        return Err(StatusError::BadLength);
    }
    let end = 4 + length;
    if frame.len() < end {
        return Err(StatusError::Incomplete);
    }
    let body = &frame[2..end - 1];
    if checksum(body) != frame[end - 1] {
        return Err(StatusError::BadChecksum);
    }
    Ok(Status {
        id,
        error: frame[4],
        data: Vec::from_slice(&frame[5..end - 1]).unwrap(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Nothing,
    Partial(StatusError),
    Done(Result<Status, StatusError>),
}

pub fn parse_reply(received: &[u8], request: &[u8]) -> Reply {
    if request.starts_with(received) {
        return Reply::Nothing;
    }
    match parse_status(strip_echo(received, request)) {
        Err(error @ (StatusError::Incomplete | StatusError::BadHeader)) => Reply::Partial(error),
        result => Reply::Done(result),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_matches_feetech_reference() {
        assert_eq!(ping(1).as_slice(), &[0xFF, 0xFF, 0x01, 0x02, 0x01, 0xFB]);
    }

    #[test]
    fn read_asks_for_a_length_from_an_address() {
        assert_eq!(
            read(0, 21, 2).as_slice(),
            &[0xFF, 0xFF, 0x00, 0x04, 0x02, 21, 0x02, 0xE2]
        );
    }

    #[test]
    fn read_present_position_matches_feetech_reference() {
        assert_eq!(
            read(1, PRESENT_POSITION, 2).as_slice(),
            &[0xFF, 0xFF, 0x01, 0x04, 0x02, 0x38, 0x02, 0xBE]
        );
    }

    #[test]
    fn position_is_big_endian() {
        let status = Status {
            id: 1,
            error: 0,
            data: Vec::from_slice(&[0x01, 0xF4]).unwrap(),
        };

        assert_eq!(position(&status), Some(500));
    }

    #[test]
    fn position_needs_exactly_two_bytes() {
        let status = Status {
            id: 1,
            error: 0,
            data: Vec::from_slice(&[0x01]).unwrap(),
        };

        assert_eq!(position(&status), None);
    }

    #[test]
    fn action_is_broadcast() {
        assert_eq!(action().as_slice(), &[0xFF, 0xFF, 0xFE, 0x02, 0x05, 0xFA]);
    }

    #[test]
    fn reg_write_position_is_big_endian_from_goal_position() {
        let packet = reg_write_position(0, 0x0200, 0, 1000);

        assert_eq!(
            packet.as_slice(),
            &[0xFF, 0xFF, 0x00, 0x09, 0x04, 42, 0x02, 0x00, 0x00, 0x00, 0x03, 0xE8, 0xDB]
        );
    }

    #[test]
    fn set_id_unlocks_writes_and_locks_under_the_new_id() {
        let [unlock, write, lock] = set_id(1, 0);

        assert_eq!(
            unlock.as_slice(),
            &[0xFF, 0xFF, 0x01, 0x04, 0x03, 48, 0x00, 0xC7]
        );
        assert_eq!(
            write.as_slice(),
            &[0xFF, 0xFF, 0x01, 0x04, 0x03, 5, 0x00, 0xF2]
        );
        assert_eq!(
            lock.as_slice(),
            &[0xFF, 0xFF, 0x00, 0x04, 0x03, 48, 0x01, 0xC7]
        );
    }

    #[test]
    fn parses_ping_reply_after_leading_noise() {
        let status = parse_status(&[0x00, 0xFF, 0xFF, 0x01, 0x02, 0x00, 0xFC]).unwrap();

        assert_eq!(status.id, 1);
        assert_eq!(status.error, 0);
        assert!(status.data.is_empty());
    }

    #[test]
    fn parses_reply_with_data() {
        let reply = [0xFF, 0xFF, 0x01, 0x04, 0x00, 0x01, 0xF4, 0x05];

        let status = parse_status(&reply).unwrap();

        assert_eq!(status.data.as_slice(), &[0x01, 0xF4]);
    }

    #[test]
    fn half_duplex_echo_of_the_request_is_skipped() {
        let request = ping(1);
        let mut bus = Vec::<u8, 32>::from_slice(&request).unwrap();
        bus.extend_from_slice(&[0xFF, 0xFF, 0x01, 0x02, 0x00, 0xFC])
            .unwrap();

        let status = parse_status(strip_echo(&bus, &request)).unwrap();

        assert_eq!(status.error, 0);
    }

    #[test]
    fn reply_without_echo_is_left_untouched() {
        let reply = [0xFF, 0xFF, 0x01, 0x02, 0x00, 0xFC];

        assert_eq!(strip_echo(&reply, &ping(1)), &reply);
    }

    const PING_1_STATUS: [u8; 6] = [0xFF, 0xFF, 0x01, 0x02, 0x00, 0xFC];

    fn echo_then(status: &[u8]) -> Vec<u8, 32> {
        let mut bus: Vec<u8, 32> = Vec::from_slice(&ping(1)).unwrap();
        bus.extend_from_slice(status).unwrap();
        bus
    }

    #[test]
    fn nothing_or_part_of_the_echo_is_no_reply_yet() {
        let request = ping(1);
        assert_eq!(parse_reply(&[], &request), Reply::Nothing);
        assert_eq!(parse_reply(&request[..3], &request), Reply::Nothing);
        assert_eq!(parse_reply(&request, &request), Reply::Nothing);
    }

    #[test]
    fn echo_and_part_of_the_status_is_partial() {
        assert_eq!(
            parse_reply(&echo_then(&PING_1_STATUS[..1]), &ping(1)),
            Reply::Partial(StatusError::BadHeader)
        );
        assert_eq!(
            parse_reply(&echo_then(&PING_1_STATUS[..4]), &ping(1)),
            Reply::Partial(StatusError::Incomplete)
        );
    }

    #[test]
    fn echo_and_status_is_done() {
        let Reply::Done(Ok(status)) = parse_reply(&echo_then(&PING_1_STATUS), &ping(1)) else {
            panic!();
        };
        assert_eq!((status.id, status.error), (1, 0));
    }

    #[test]
    fn status_without_echo_is_done() {
        assert!(matches!(
            parse_reply(&PING_1_STATUS, &ping(1)),
            Reply::Done(Ok(_))
        ));
    }

    #[test]
    fn corrupt_status_is_done_with_its_error() {
        assert_eq!(
            parse_reply(&echo_then(&[0xFF, 0xFF, 0x01, 0x02, 0x00, 0x00]), &ping(1)),
            Reply::Done(Err(StatusError::BadChecksum))
        );
    }

    #[test]
    fn rejects_corrupted_reply() {
        assert_eq!(
            parse_status(&[0xFF, 0xFF, 0x01, 0x02, 0x00, 0x00]),
            Err(StatusError::BadChecksum)
        );
    }

    #[test]
    fn reports_truncated_reply() {
        assert_eq!(
            parse_status(&[0xFF, 0xFF, 0x01, 0x02, 0x00]),
            Err(StatusError::Incomplete)
        );
    }
}
