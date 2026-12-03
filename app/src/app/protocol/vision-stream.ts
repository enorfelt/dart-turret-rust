export const STREAM_VERSION = 2;
const HEADER_LENGTH = 9;
const BOX_LENGTH = 11;
const FLAG_RECOGNITION = 1 << 0;
const FLAG_ENROLLING = 1 << 1;

export type BoxKind = 'unknown' | 'protected' | 'target' | 'person';

const KINDS: readonly BoxKind[] = ['unknown', 'protected', 'target', 'person'];

export interface VisionBox {
  track: number;
  kind: BoxKind;
  confidence: number;
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface VisionFrame {
  recognition: boolean;
  enrolling: boolean;
  seq: number;
  width: number;
  height: number;
  boxes: VisionBox[];
  jpeg: ArrayBuffer;
}

export class StreamError extends Error {
  override name = 'StreamError';
}

export function decodeVisionFrame(buffer: ArrayBuffer): VisionFrame {
  const view = new DataView(buffer);
  if (view.byteLength < HEADER_LENGTH) throw new StreamError('Vision frame too short');
  const version = view.getUint8(0);
  if (version !== STREAM_VERSION) {
    throw new StreamError(
      `Camera speaks stream version ${version}, this app only knows ${STREAM_VERSION}`,
    );
  }
  const flags = view.getUint8(1);
  const count = view.getUint8(8);
  const end = HEADER_LENGTH + count * BOX_LENGTH;
  if (view.byteLength < end) throw new StreamError('Vision frame too short');

  const boxes: VisionBox[] = [];
  for (let at = HEADER_LENGTH; at < end; at += BOX_LENGTH) {
    const kind = KINDS[view.getUint8(at + 1)];
    if (!kind) throw new StreamError(`Unknown box kind ${view.getUint8(at + 1)}`);
    boxes.push({
      track: view.getUint8(at),
      kind,
      confidence: view.getUint8(at + 2),
      x: view.getUint16(at + 3, true),
      y: view.getUint16(at + 5, true),
      width: view.getUint16(at + 7, true),
      height: view.getUint16(at + 9, true),
    });
  }

  return {
    recognition: (flags & FLAG_RECOGNITION) !== 0,
    enrolling: (flags & FLAG_ENROLLING) !== 0,
    seq: view.getUint16(2, true),
    width: view.getUint16(4, true),
    height: view.getUint16(6, true),
    boxes,
    jpeg: buffer.slice(end),
  };
}
