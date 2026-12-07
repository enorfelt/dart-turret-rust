use std::sync::{Condvar, Mutex};

use vision_core::stream::{StreamBox, MAX_STREAM_BOXES};

use crate::face::Image;

pub struct Slot<T> {
    value: Mutex<Option<T>>,
    filled: Condvar,
}

impl<T> Slot<T> {
    pub fn new() -> Self {
        Self {
            value: Mutex::new(None),
            filled: Condvar::new(),
        }
    }

    pub fn put(&self, value: T) -> Option<T> {
        let replaced = self.value.lock().unwrap().replace(value);
        self.filled.notify_one();
        replaced
    }

    pub fn take(&self) -> T {
        let guard = self.value.lock().unwrap();
        self.filled
            .wait_while(guard, |value| value.is_none())
            .unwrap()
            .take()
            .expect("slot is filled")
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
            // One each for the detect slot, detection, the encode slot, the encoder and the camera's next frame.
            pool: Pool::new(5),
        }
    }
}
