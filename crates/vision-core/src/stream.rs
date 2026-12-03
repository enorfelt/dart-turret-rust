use crate::identity::Class;
use crate::rect::Rect;

pub const VERSION: u8 = 2;
pub const HEADER_LEN: usize = 9;
pub const BOX_LEN: usize = 11;
pub const MAX_STREAM_BOXES: usize = 8;

pub const FLAG_RECOGNITION: u8 = 1 << 0;
pub const FLAG_ENROLLING: u8 = 1 << 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoxKind {
    Face(Class),
    Person,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamBox {
    pub track: u8,
    pub kind: BoxKind,
    pub confidence: u8,
    pub rect: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamHeader {
    pub flags: u8,
    pub seq: u16,
    pub width: u16,
    pub height: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    TooShort,
    UnknownVersion(u8),
    BadKind(u8),
}

pub const fn frame_header_len(boxes: usize) -> usize {
    HEADER_LEN + boxes * BOX_LEN
}

pub fn kind_code(kind: BoxKind) -> u8 {
    match kind {
        BoxKind::Face(Class::Unknown) => 0,
        BoxKind::Face(Class::Protected) => 1,
        BoxKind::Face(Class::Target) => 2,
        BoxKind::Person => 3,
    }
}

fn kind_from_code(code: u8) -> Result<BoxKind, DecodeError> {
    match code {
        0 => Ok(BoxKind::Face(Class::Unknown)),
        1 => Ok(BoxKind::Face(Class::Protected)),
        2 => Ok(BoxKind::Face(Class::Target)),
        3 => Ok(BoxKind::Person),
        other => Err(DecodeError::BadKind(other)),
    }
}

pub fn encode_header(header: &StreamHeader, boxes: &[StreamBox], out: &mut [u8]) -> usize {
    let boxes = &boxes[..boxes.len().min(MAX_STREAM_BOXES)];
    let len = frame_header_len(boxes.len());
    let out = &mut out[..len];
    out[0] = VERSION;
    out[1] = header.flags;
    out[2..4].copy_from_slice(&header.seq.to_le_bytes());
    out[4..6].copy_from_slice(&header.width.to_le_bytes());
    out[6..8].copy_from_slice(&header.height.to_le_bytes());
    out[8] = boxes.len() as u8;
    for (item, chunk) in boxes
        .iter()
        .zip(out[HEADER_LEN..].chunks_exact_mut(BOX_LEN))
    {
        chunk[0] = item.track;
        chunk[1] = kind_code(item.kind);
        chunk[2] = item.confidence;
        let x = item.rect.x0.max(0) as u16;
        let y = item.rect.y0.max(0) as u16;
        chunk[3..5].copy_from_slice(&x.to_le_bytes());
        chunk[5..7].copy_from_slice(&y.to_le_bytes());
        chunk[7..9].copy_from_slice(&(item.rect.width() as u16).to_le_bytes());
        chunk[9..11].copy_from_slice(&(item.rect.height() as u16).to_le_bytes());
    }
    len
}

pub fn decode(
    bytes: &[u8],
) -> Result<
    (
        StreamHeader,
        heapless::Vec<StreamBox, MAX_STREAM_BOXES>,
        &[u8],
    ),
    DecodeError,
> {
    if bytes.len() < HEADER_LEN {
        return Err(DecodeError::TooShort);
    }
    if bytes[0] != VERSION {
        return Err(DecodeError::UnknownVersion(bytes[0]));
    }
    let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
    let header = StreamHeader {
        flags: bytes[1],
        seq: u16_at(2),
        width: u16_at(4),
        height: u16_at(6),
    };
    let count = usize::from(bytes[8]).min(MAX_STREAM_BOXES);
    let end = frame_header_len(count);
    if bytes.len() < end {
        return Err(DecodeError::TooShort);
    }
    let mut boxes = heapless::Vec::new();
    for chunk in bytes[HEADER_LEN..end].chunks_exact(BOX_LEN) {
        let at = |i: usize| u16::from_le_bytes([chunk[i], chunk[i + 1]]) as i16;
        let (x, y, w, h) = (at(3), at(5), at(7), at(9));
        let _ = boxes.push(StreamBox {
            track: chunk[0],
            kind: kind_from_code(chunk[1])?,
            confidence: chunk[2],
            rect: Rect::new(x, y, x + w, y + h),
        });
    }
    Ok((header, boxes, &bytes[end..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: StreamHeader = StreamHeader {
        flags: FLAG_RECOGNITION,
        seq: 0x0102,
        width: 320,
        height: 240,
    };

    const BOXES: [StreamBox; 2] = [
        StreamBox {
            track: 7,
            kind: BoxKind::Face(Class::Target),
            confidence: 83,
            rect: Rect::new(100, 50, 160, 130),
        },
        StreamBox {
            track: 4,
            kind: BoxKind::Person,
            confidence: 77,
            rect: Rect::new(40, 20, 120, 220),
        },
    ];

    const FRAME_V2: [u8; 31 + 2] = [
        0x02, 0x01, 0x02, 0x01, 0x40, 0x01, 0xF0, 0x00, 0x02, //
        0x07, 0x02, 0x53, 0x64, 0x00, 0x32, 0x00, 0x3C, 0x00, 0x50, 0x00, //
        0x04, 0x03, 0x4D, 0x28, 0x00, 0x14, 0x00, 0x50, 0x00, 0xC8, 0x00, //
        0xFF, 0xD8,
    ];

    #[test]
    fn encodes_header_and_boxes() {
        let mut out = [0u8; 64];

        let len = encode_header(&HEADER, &BOXES, &mut out);

        assert_eq!(len, 31);
        assert_eq!(&out[..len], &FRAME_V2[..31]);
    }

    #[test]
    fn decodes_header_boxes_and_jpeg() {
        let (header, boxes, jpeg) = decode(&FRAME_V2).unwrap();

        assert_eq!(header, HEADER);
        assert_eq!(boxes.as_slice(), BOXES);
        assert_eq!(jpeg, [0xFF, 0xD8]);
    }

    #[test]
    fn empty_frame_is_just_the_header() {
        let mut out = [0u8; HEADER_LEN];
        let header = StreamHeader {
            flags: 0,
            seq: 0,
            width: 320,
            height: 240,
        };

        assert_eq!(encode_header(&header, &[], &mut out), HEADER_LEN);
        assert_eq!(out, [0x02, 0x00, 0x00, 0x00, 0x40, 0x01, 0xF0, 0x00, 0x00]);
    }

    #[test]
    fn negative_box_origin_is_clamped() {
        let mut out = [0u8; 32];
        let item = StreamBox {
            track: 1,
            kind: BoxKind::Face(Class::Unknown),
            confidence: 0,
            rect: Rect::new(-5, -3, 20, 30),
        };

        encode_header(&HEADER, &[item], &mut out);

        assert_eq!(&out[12..16], [0x00, 0x00, 0x00, 0x00]);
    }

    #[test]
    fn rejects_truncated_and_foreign_frames() {
        assert_eq!(decode(&FRAME_V2[..8]), Err(DecodeError::TooShort));
        assert_eq!(decode(&FRAME_V2[..20]), Err(DecodeError::TooShort));
        let mut foreign = FRAME_V2;
        foreign[0] = 1;
        assert_eq!(decode(&foreign), Err(DecodeError::UnknownVersion(1)));
        let mut bad = FRAME_V2;
        bad[10] = 5;
        assert_eq!(decode(&bad), Err(DecodeError::BadKind(5)));
    }
}
