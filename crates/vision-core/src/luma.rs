use alloc::vec::Vec;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Luma {
    pub width: u16,
    pub height: u16,
    pub pixels: Vec<u8>,
}

fn luma_of(high: u8, low: u8) -> u32 {
    let rgb = u16::from_be_bytes([high, low]);
    let r = u32::from(rgb >> 11) * 255 / 31;
    let g = u32::from((rgb >> 5) & 0x3F) * 255 / 63;
    let b = u32::from(rgb & 0x1F) * 255 / 31;
    (r * 77 + g * 150 + b * 29) / 256
}

impl Luma {
    pub fn at(&self, x: u16, y: u16) -> u8 {
        self.pixels[usize::from(y) * usize::from(self.width) + usize::from(x)]
    }

    pub fn fill_half_from_rgb565be(&mut self, rgb: &[u8], width: u16, height: u16) {
        self.width = width / 2;
        self.height = height / 2;
        self.pixels.clear();
        let stride = usize::from(width) * 2;
        let pixel = |x: usize, y: usize| {
            let i = y * stride + x * 2;
            luma_of(rgb[i], rgb[i + 1])
        };
        for y in 0..usize::from(self.height) {
            for x in 0..usize::from(self.width) {
                let (x0, y0) = (x * 2, y * 2);
                let sum =
                    pixel(x0, y0) + pixel(x0 + 1, y0) + pixel(x0, y0 + 1) + pixel(x0 + 1, y0 + 1);
                self.pixels.push((sum / 4) as u8);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn frame(width: u16, height: u16, pixel: [u8; 2]) -> alloc::vec::Vec<u8> {
        vec![pixel; usize::from(width) * usize::from(height)].concat()
    }

    #[test]
    fn white_is_255_and_black_is_0() {
        let mut luma = Luma::default();
        luma.fill_half_from_rgb565be(&frame(4, 2, [0xFF, 0xFF]), 4, 2);
        assert_eq!((luma.width, luma.height), (2, 1));
        assert_eq!(luma.pixels, [255, 255]);
        luma.fill_half_from_rgb565be(&frame(4, 2, [0x00, 0x00]), 4, 2);
        assert_eq!(luma.pixels, [0, 0]);
    }

    #[test]
    fn pure_green_matches_mean_luma_weights() {
        let mut luma = Luma::default();
        luma.fill_half_from_rgb565be(&frame(2, 2, [0x07, 0xE0]), 2, 2);
        assert_eq!(luma.pixels, [149]);
    }

    #[test]
    fn odd_sizes_round_down() {
        let mut luma = Luma::default();
        luma.fill_half_from_rgb565be(&frame(5, 3, [0xFF, 0xFF]), 5, 3);
        assert_eq!((luma.width, luma.height, luma.pixels.len()), (2, 1, 2));
    }

    #[test]
    fn refilling_a_smaller_frame_shrinks_it() {
        let mut luma = Luma::default();
        luma.fill_half_from_rgb565be(&frame(8, 8, [0xFF, 0xFF]), 8, 8);
        luma.fill_half_from_rgb565be(&frame(4, 4, [0xFF, 0xFF]), 4, 4);
        assert_eq!(luma.pixels.len(), 4);
        assert_eq!(luma.at(1, 1), 255);
    }

    #[test]
    fn averages_each_two_by_two_block() {
        let mut rgb = frame(2, 2, [0x00, 0x00]);
        rgb[0] = 0xFF;
        rgb[1] = 0xFF;
        let mut luma = Luma::default();
        luma.fill_half_from_rgb565be(&rgb, 2, 2);
        assert_eq!(luma.pixels, [63]);
    }
}
