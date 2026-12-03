use std::time::{Duration, Instant};

use esp_idf_svc::hal::delay::TickType;
use esp_idf_svc::hal::gpio::{AnyIOPin, AnyInputPin, AnyOutputPin};
use esp_idf_svc::hal::uart::{config::Config, UartDriver, UART1};
use esp_idf_svc::hal::units::Hertz;
use esp_idf_svc::sys::{EspError, ESP_ERR_TIMEOUT};
use turret_core::config::GimbalConfig;
use turret_core::scs::{self, Reply, Status, StatusError, MAX_PACKET};

const REPLY_TIMEOUT: Duration = Duration::from_millis(20);

#[derive(Debug)]
pub enum ReplyError {
    Bus(EspError),
    NoReply,
    Corrupt(StatusError),
    Flags(u8),
    WrongServo(u8),
}

impl core::fmt::Display for ReplyError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Bus(error) => write!(f, "bus error: {error}"),
            Self::NoReply => write!(f, "no reply"),
            Self::Corrupt(error) => write!(f, "corrupt reply: {error:?}"),
            Self::Flags(flags) => write!(f, "servo reported error flags {flags:#04x}"),
            Self::WrongServo(id) => write!(f, "reply came from servo {id}"),
        }
    }
}

pub struct Gimbal {
    uart: UartDriver<'static>,
    config: GimbalConfig,
}

impl Gimbal {
    pub fn new(
        uart: UART1<'static>,
        tx: AnyOutputPin<'static>,
        rx: AnyInputPin<'static>,
        config: GimbalConfig,
    ) -> Result<Self, EspError> {
        let uart = UartDriver::new(
            uart,
            tx,
            rx,
            Option::<AnyIOPin>::None,
            Option::<AnyIOPin>::None,
            &Config::new().baudrate(Hertz(config.baud)),
        )?;
        Ok(Self { uart, config })
    }

    pub fn config(&self) -> &GimbalConfig {
        &self.config
    }

    pub fn move_to(
        &self,
        pan: u16,
        tilt: u16,
        pan_speed: u16,
        tilt_speed: u16,
    ) -> Result<(u16, u16), EspError> {
        let pan = self.config.pan.clamp(pan);
        let tilt = self.config.tilt.clamp(tilt);
        self.uart.write(&scs::reg_write_position(
            self.config.pan_id,
            self.config.pan.servo_position(pan),
            0,
            pan_speed,
        ))?;
        self.uart.write(&scs::reg_write_position(
            self.config.tilt_id,
            self.config.tilt.servo_position(tilt),
            0,
            tilt_speed,
        ))?;
        self.uart.write(&scs::action())?;
        Ok((pan, tilt))
    }

    pub fn ping(&self, id: u8) -> Result<Status, ReplyError> {
        self.transact(&scs::ping(id))
    }

    pub fn present_position(&self) -> Result<(u16, u16), ReplyError> {
        let pan = self.read_position(self.config.pan_id)?;
        let tilt = self.read_position(self.config.tilt_id)?;
        Ok((
            self.config.pan.logical_position(pan),
            self.config.tilt.logical_position(tilt),
        ))
    }

    pub fn read_registers(&self, id: u8, address: u8, len: u8) -> Result<Status, ReplyError> {
        self.transact(&scs::read(id, address, len))
    }

    pub fn write_register(&self, id: u8, address: u8, value: u8) -> Result<Status, ReplyError> {
        self.transact(&scs::write_byte(id, address, value))
    }

    pub fn set_id(&self, old: u8, new: u8) -> Result<(), ReplyError> {
        for request in scs::set_id(old, new) {
            let status = self.transact(&request)?;
            if status.error != 0 {
                return Err(ReplyError::Flags(status.error));
            }
        }
        Ok(())
    }

    fn read_position(&self, id: u8) -> Result<u16, ReplyError> {
        let status = self.read_registers(id, scs::PRESENT_POSITION, 2)?;
        if status.id != id {
            return Err(ReplyError::WrongServo(status.id));
        }
        scs::position(&status).ok_or(ReplyError::Corrupt(StatusError::BadLength))
    }

    fn transact(&self, request: &[u8]) -> Result<Status, ReplyError> {
        self.uart.clear_rx().map_err(ReplyError::Bus)?;
        self.uart.write(request).map_err(ReplyError::Bus)?;
        let deadline = Instant::now() + REPLY_TIMEOUT;
        let mut buffer = [0u8; 2 * MAX_PACKET];
        let mut received = 0;
        loop {
            let pending = match scs::parse_reply(&buffer[..received], request) {
                Reply::Done(result) => return result.map_err(ReplyError::Corrupt),
                pending => pending,
            };
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() || received == buffer.len() {
                return Err(match pending {
                    Reply::Partial(error) => ReplyError::Corrupt(error),
                    _ => ReplyError::NoReply,
                });
            }
            match self
                .uart
                .read(&mut buffer[received..], TickType::from(remaining).ticks())
            {
                Ok(count) => received += count,
                Err(error) if error.code() == ESP_ERR_TIMEOUT => {}
                Err(error) => return Err(ReplyError::Bus(error)),
            }
        }
    }
}
