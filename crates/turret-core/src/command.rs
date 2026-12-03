use core::ops::RangeInclusive;

use crate::scs::{BROADCAST_ID, ID, LOCK};

pub const PUSHER_TEST_US: RangeInclusive<u16> = 500..=2500;
pub const NO_TRACK: u8 = 0xFF;
pub const REGISTER_READ_LEN: RangeInclusive<u8> = 1..=8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FireMode {
    Single,
    Burst,
    Auto,
}

impl TryFrom<u8> for FireMode {
    type Error = ();

    fn try_from(mode: u8) -> Result<Self, ()> {
        match mode {
            0 => Ok(Self::Single),
            1 => Ok(Self::Burst),
            2 => Ok(Self::Auto),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FireRequest {
    pub mode: FireMode,
    pub throttle_pct: u8,
    pub burst: u8,
}

impl FireRequest {
    pub const MAX_THROTTLE_PCT: u8 = 100;

    pub fn throttle_permille(&self) -> u16 {
        u16::from(self.throttle_pct.min(Self::MAX_THROTTLE_PCT)) * 10
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Move {
        pan: u16,
        tilt: u16,
        pan_speed: u16,
        tilt_speed: u16,
    },
    Fire(FireRequest),
    CeaseFire,
    Battery,
    Arm,
    Disarm,
    Status,
    Ping(u8),
    SetId {
        old: u8,
        new: u8,
    },
    ReadRegister {
        id: u8,
        address: u8,
        len: u8,
    },
    WriteRegister {
        id: u8,
        address: u8,
        value: u8,
    },
    Pusher(Option<u16>),
    Unpair,
    Link,
    AutoAim {
        on: bool,
        track: Option<u8>,
    },
    Help,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    Empty,
    Unknown,
    Missing(&'static str),
    Invalid(&'static str),
}

pub fn parse(line: &str) -> Result<Command, ParseError> {
    let line = line.trim();
    let mut fields = line.split(';');
    let head = fields.next().unwrap_or_default();
    match head {
        "" => Err(ParseError::Empty),
        "P" => parse_move(&mut fields),
        "F" => parse_fire(&mut fields),
        "B" => Ok(Command::Battery),
        _ => parse_console(line),
    }
}

fn parse_move<'a>(fields: &mut impl Iterator<Item = &'a str>) -> Result<Command, ParseError> {
    Ok(Command::Move {
        pan: field(fields, "pan")?,
        tilt: field(fields, "tilt")?,
        pan_speed: field(fields, "pan speed")?,
        tilt_speed: field(fields, "tilt speed")?,
    })
}

fn parse_fire<'a>(fields: &mut impl Iterator<Item = &'a str>) -> Result<Command, ParseError> {
    let trigger: u8 = field(fields, "fire")?;
    if trigger == 0 {
        return Ok(Command::CeaseFire);
    }
    let mode = FireMode::try_from(field::<u8>(fields, "mode")?)
        .map_err(|()| ParseError::Invalid("mode"))?;
    let throttle_pct: u8 = field(fields, "throttle")?;
    if throttle_pct > FireRequest::MAX_THROTTLE_PCT {
        return Err(ParseError::Invalid("throttle"));
    }
    let burst = fields
        .next()
        .map(|burst| {
            burst
                .trim()
                .parse()
                .map_err(|_| ParseError::Invalid("burst"))
        })
        .transpose()?
        .unwrap_or(1);
    Ok(Command::Fire(FireRequest {
        mode,
        throttle_pct,
        burst,
    }))
}

fn parse_console(line: &str) -> Result<Command, ParseError> {
    let mut words = line.split_whitespace();
    let verb = words.next().unwrap_or_default();
    let command = if verb.eq_ignore_ascii_case("arm") {
        Command::Arm
    } else if verb.eq_ignore_ascii_case("disarm") {
        Command::Disarm
    } else if verb.eq_ignore_ascii_case("status") {
        Command::Status
    } else if verb.eq_ignore_ascii_case("unpair") {
        Command::Unpair
    } else if verb.eq_ignore_ascii_case("link") {
        Command::Link
    } else if verb.eq_ignore_ascii_case("help") {
        Command::Help
    } else if verb.eq_ignore_ascii_case("ping") {
        Command::Ping(field(&mut words, "id")?)
    } else if verb.eq_ignore_ascii_case("setid") {
        Command::SetId {
            old: servo_id(&mut words, "old id")?,
            new: servo_id(&mut words, "new id")?,
        }
    } else if verb.eq_ignore_ascii_case("regr") {
        parse_register_read(&mut words)?
    } else if verb.eq_ignore_ascii_case("regw") {
        Command::WriteRegister {
            id: servo_id(&mut words, "id")?,
            address: register_address(&mut words)?,
            value: field(&mut words, "value")?,
        }
    } else if verb.eq_ignore_ascii_case("auto") {
        parse_auto_aim(&mut words)?
    } else if verb.eq_ignore_ascii_case("pusher") {
        parse_pusher(&mut words)?
    } else {
        return Err(ParseError::Unknown);
    };
    Ok(command)
}

fn parse_auto_aim<'a>(words: &mut impl Iterator<Item = &'a str>) -> Result<Command, ParseError> {
    let word = words.next().ok_or(ParseError::Missing("on or off"))?;
    let on = if word.eq_ignore_ascii_case("on") {
        true
    } else if word.eq_ignore_ascii_case("off") {
        false
    } else {
        return Err(ParseError::Invalid("on or off"));
    };
    let track = words
        .next()
        .map(|word| match word.parse::<u8>() {
            Ok(track) if track != NO_TRACK => Ok(track),
            _ => Err(ParseError::Invalid("track")),
        })
        .transpose()?;
    if track.is_some() && !on {
        return Err(ParseError::Invalid("track"));
    }
    Ok(Command::AutoAim { on, track })
}

fn parse_pusher<'a>(words: &mut impl Iterator<Item = &'a str>) -> Result<Command, ParseError> {
    let word = words.next().ok_or(ParseError::Missing("pulse"))?;
    if word.eq_ignore_ascii_case("off") {
        return Ok(Command::Pusher(None));
    }
    match word.parse() {
        Ok(pulse_us) if PUSHER_TEST_US.contains(&pulse_us) => Ok(Command::Pusher(Some(pulse_us))),
        _ => Err(ParseError::Invalid("pulse")),
    }
}

fn parse_register_read<'a>(
    words: &mut impl Iterator<Item = &'a str>,
) -> Result<Command, ParseError> {
    let id = servo_id(words, "id")?;
    let address = field(words, "address")?;
    let len = match words.next() {
        Some(word) => word.parse().map_err(|_| ParseError::Invalid("length"))?,
        None => 1,
    };
    if !REGISTER_READ_LEN.contains(&len) {
        return Err(ParseError::Invalid("length"));
    }
    Ok(Command::ReadRegister { id, address, len })
}

fn register_address<'a>(words: &mut impl Iterator<Item = &'a str>) -> Result<u8, ParseError> {
    let address = field(words, "address")?;
    if address == ID || address == LOCK {
        return Err(ParseError::Invalid("address"));
    }
    Ok(address)
}

fn servo_id<'a>(
    words: &mut impl Iterator<Item = &'a str>,
    name: &'static str,
) -> Result<u8, ParseError> {
    let id: u8 = field(words, name)?;
    if id >= BROADCAST_ID {
        return Err(ParseError::Invalid(name));
    }
    Ok(id)
}

fn field<'a, T: core::str::FromStr>(
    fields: &mut impl Iterator<Item = &'a str>,
    name: &'static str,
) -> Result<T, ParseError> {
    fields
        .next()
        .ok_or(ParseError::Missing(name))?
        .trim()
        .parse()
        .map_err(|_| ParseError::Invalid(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_app_move() {
        assert_eq!(
            parse("P;512;300;100;50"),
            Ok(Command::Move {
                pan: 512,
                tilt: 300,
                pan_speed: 100,
                tilt_speed: 50
            })
        );
    }

    #[test]
    fn move_needs_all_four_fields() {
        assert_eq!(
            parse("P;512;300;100"),
            Err(ParseError::Missing("tilt speed"))
        );
    }

    #[test]
    fn rejects_non_numeric_fields() {
        assert_eq!(parse("P;abc;300;100;50"), Err(ParseError::Invalid("pan")));
    }

    #[test]
    fn parses_fire_with_trailing_fields() {
        assert_eq!(
            parse("F;1;1;80;3;0"),
            Ok(Command::Fire(FireRequest {
                mode: FireMode::Burst,
                throttle_pct: 80,
                burst: 3
            }))
        );
    }

    #[test]
    fn fire_without_burst_defaults_to_one() {
        assert_eq!(
            parse("F;1;0;40"),
            Ok(Command::Fire(FireRequest {
                mode: FireMode::Single,
                throttle_pct: 40,
                burst: 1
            }))
        );
    }

    #[test]
    fn fire_zero_is_cease_fire() {
        assert_eq!(parse("F;0;2;80;3;0"), Ok(Command::CeaseFire));
    }

    #[test]
    fn fire_rejects_unknown_mode_and_overthrottle() {
        assert_eq!(parse("F;1;7;80;3;0"), Err(ParseError::Invalid("mode")));
        assert_eq!(parse("F;1;0;101;3;0"), Err(ParseError::Invalid("throttle")));
    }

    #[test]
    fn throttle_percent_maps_to_permille() {
        let request = |throttle_pct| FireRequest {
            mode: FireMode::Single,
            throttle_pct,
            burst: 1,
        };

        assert_eq!(request(0).throttle_permille(), 0);
        assert_eq!(request(50).throttle_permille(), 500);
        assert_eq!(request(100).throttle_permille(), 1000);
        assert_eq!(request(255).throttle_permille(), 1000);
    }

    #[test]
    fn parses_battery_request() {
        assert_eq!(parse("B;"), Ok(Command::Battery));
        assert_eq!(parse("S;anything"), Err(ParseError::Unknown));
    }

    #[test]
    fn parses_console_words_case_insensitively() {
        assert_eq!(parse(" ARM "), Ok(Command::Arm));
        assert_eq!(parse("disarm"), Ok(Command::Disarm));
        assert_eq!(parse("Status"), Ok(Command::Status));
        assert_eq!(parse("help"), Ok(Command::Help));
        assert_eq!(parse("ping 1"), Ok(Command::Ping(1)));
        assert_eq!(parse("Unpair"), Ok(Command::Unpair));
    }

    #[test]
    fn parses_link() {
        assert_eq!(parse("link"), Ok(Command::Link));
        assert_eq!(parse("LINK"), Ok(Command::Link));
    }

    #[test]
    fn parses_auto_aim() {
        assert_eq!(
            parse("auto on 4"),
            Ok(Command::AutoAim {
                on: true,
                track: Some(4)
            })
        );
        assert_eq!(
            parse("auto on"),
            Ok(Command::AutoAim {
                on: true,
                track: None
            })
        );
        assert_eq!(
            parse("AUTO off"),
            Ok(Command::AutoAim {
                on: false,
                track: None
            })
        );
        assert_eq!(parse("auto"), Err(ParseError::Missing("on or off")));
        assert_eq!(parse("auto maybe"), Err(ParseError::Invalid("on or off")));
        assert_eq!(parse("auto on x"), Err(ParseError::Invalid("track")));
        assert_eq!(parse("auto on 255"), Err(ParseError::Invalid("track")));
        assert_eq!(parse("auto off 4"), Err(ParseError::Invalid("track")));
    }

    #[test]
    fn parses_set_id() {
        assert_eq!(parse("setid 1 0"), Ok(Command::SetId { old: 1, new: 0 }));
        assert_eq!(
            parse("SetId 0 253"),
            Ok(Command::SetId { old: 0, new: 253 })
        );
    }

    #[test]
    fn set_id_rejects_missing_and_broadcast_ids() {
        assert_eq!(parse("setid"), Err(ParseError::Missing("old id")));
        assert_eq!(parse("setid 1"), Err(ParseError::Missing("new id")));
        assert_eq!(parse("setid 254 0"), Err(ParseError::Invalid("old id")));
        assert_eq!(parse("setid 1 254"), Err(ParseError::Invalid("new id")));
        assert_eq!(parse("setid 1 x"), Err(ParseError::Invalid("new id")));
    }

    #[test]
    fn parses_register_read_with_an_optional_length() {
        assert_eq!(
            parse("regr 0 24"),
            Ok(Command::ReadRegister {
                id: 0,
                address: 24,
                len: 1
            })
        );
        assert_eq!(
            parse("regr 1 21 6"),
            Ok(Command::ReadRegister {
                id: 1,
                address: 21,
                len: 6
            })
        );
    }

    #[test]
    fn register_read_length_is_bounded() {
        assert_eq!(parse("regr 0 21 0"), Err(ParseError::Invalid("length")));
        assert_eq!(parse("regr 0 21 9"), Err(ParseError::Invalid("length")));
        assert_eq!(parse("regr 254 21"), Err(ParseError::Invalid("id")));
    }

    #[test]
    fn parses_register_write() {
        assert_eq!(
            parse("regw 0 26 0"),
            Ok(Command::WriteRegister {
                id: 0,
                address: 26,
                value: 0
            })
        );
    }

    #[test]
    fn register_write_cannot_touch_the_id_or_the_eeprom_lock() {
        assert_eq!(parse("regw 0 5 3"), Err(ParseError::Invalid("address")));
        assert_eq!(parse("regw 0 48 0"), Err(ParseError::Invalid("address")));
        assert_eq!(parse("regw 0 26"), Err(ParseError::Missing("value")));
        assert_eq!(parse("regw 0 26 256"), Err(ParseError::Invalid("value")));
    }

    #[test]
    fn parses_pusher_test_pulse() {
        assert_eq!(parse("pusher 1200"), Ok(Command::Pusher(Some(1200))));
        assert_eq!(parse("Pusher OFF"), Ok(Command::Pusher(None)));
        assert_eq!(parse("pusher 500"), Ok(Command::Pusher(Some(500))));
        assert_eq!(parse("pusher 2500"), Ok(Command::Pusher(Some(2500))));
    }

    #[test]
    fn rejects_pusher_pulses_outside_the_servo_range() {
        assert_eq!(parse("pusher"), Err(ParseError::Missing("pulse")));
        assert_eq!(parse("pusher 499"), Err(ParseError::Invalid("pulse")));
        assert_eq!(parse("pusher 2501"), Err(ParseError::Invalid("pulse")));
        assert_eq!(parse("pusher far"), Err(ParseError::Invalid("pulse")));
    }

    #[test]
    fn reports_empty_and_unknown_lines() {
        assert_eq!(parse("   "), Err(ParseError::Empty));
        assert_eq!(parse("launch"), Err(ParseError::Unknown));
        assert_eq!(parse("ping"), Err(ParseError::Missing("id")));
    }
}
