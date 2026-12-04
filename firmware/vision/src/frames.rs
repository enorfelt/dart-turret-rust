use std::sync::{Condvar, Mutex};

use vision_core::stream::{StreamBox, MAX_STREAM_BOXES};

use crate::face::Image;

pub struct Slot<T> {
    state: Mutex<(Option<T>, bool)>,
    filled: Condvar,
}

impl<T> Slot<T> {
    pub fn new() -> Self {
        Self {
            state: Mutex::new((None, false)),
            filled: Condvar::new(),
        }
    }

    pub fn put(&self, value: T) -> Option<T> {
        let replaced = self.state.lock().unwrap().0.replace(value);
        self.filled.notify_one();
        replaced
    }

    pub fn take(&self) -> T {
        let mut guard = self.state.lock().unwrap();
        guard.1 = true;
        let mut guard = self
            .filled
            .wait_while(guard, |(value, _)| value.is_none())
            .unwrap();
        guard.1 = false;
        guard.0.take().expect("slot is filled")
    }

    pub fn wants(&self) -> bool {
        let guard = self.state.lock().unwrap();
        guard.1 && guard.0.is_none()
    }
}

pub struct Pool {
    images: Mutex<Vec<Image>>,
}

impl Pool {
    pub fn new(count: usize) -> Self {
        Self {
            images: Mutex::new((0..count).map(|_| Image::default()).collect()),
        }
    }

    pub fn get(&self) -> Option<Image> {
        self.images.lock().unwrap().pop()
    }

    pub fn give(&self, image: Image) {
        self.images.lock().unwrap().push(image);
    }
}

pub struct EncodeJob {
    pub image: Image,
    pub boxes: heapless::Vec<StreamBox, MAX_STREAM_BOXES>,
    pub flags: u8,
}

pub struct Frames {
    pub detect: Slot<Image>,
    pub encode: Slot<EncodeJob>,
    pub pool: Pool,
}

impl Frames {
    pub fn new() -> Self {
        Self {
            detect: Slot::new(),
            encode: Slot::new(),
            pool: Pool::new(3),
        }
    }
}
