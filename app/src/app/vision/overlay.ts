import { BoxKind, VisionBox } from '../protocol/vision-stream';

export const OVERLAY_TUNING = {
  torsoBelowFaceHeights: 1.5,
  torsoMarkerRadius: 6,
  crosshairRadius: 10,
  edgeMargin: 8,
  labelHeight: 16,
  chestFraction: 0.3,
  shoulderRatio: 0.5,
} as const;

export interface Point {
  x: number;
  y: number;
}

export function torsoHint(face: VisionBox): Point {
  return {
    x: face.x + face.width / 2,
    y: face.y + face.height / 2 + OVERLAY_TUNING.torsoBelowFaceHeights * face.height,
  };
}

export interface TorsoMarker extends Point {
  offscreen: boolean;
}

export function placeTorsoMarker(face: VisionBox, width: number, height: number): TorsoMarker {
  const hint = torsoHint(face);
  const margin = OVERLAY_TUNING.edgeMargin;
  const x = Math.min(Math.max(hint.x, margin), width - margin);
  const bottom = height - margin;
  return hint.y > bottom ? { x, y: bottom, offscreen: true } : { x, y: hint.y, offscreen: false };
}

export function labelTop(face: VisionBox): number {
  const above = face.y - OVERLAY_TUNING.labelHeight;
  return above >= 0 ? above : face.y;
}

export function chestPoint(box: VisionBox, width: number, height: number): Point {
  const fromHeight = OVERLAY_TUNING.chestFraction * box.height;
  const offset =
    box.y + box.height >= height
      ? Math.max(OVERLAY_TUNING.shoulderRatio * box.width, fromHeight)
      : fromHeight;
  return { x: box.x + box.width / 2, y: box.y + offset };
}

export function describeBoxes(boxes: readonly VisionBox[]): string {
  const faces = boxes.filter((box) => box.kind !== 'person');
  const people = boxes.length - faces.length;
  const peopleText = `${people} ${people === 1 ? 'person' : 'people'}`;
  if (people === 0) return describeFaces(faces);
  return faces.length === 0 ? peopleText : `${describeFaces(faces)}, ${peopleText}`;
}

function describeFaces(faces: readonly VisionBox[]): string {
  if (faces.length === 0) return 'no faces';
  const counts = new Map<BoxKind, number>();
  for (const face of faces) counts.set(face.kind, (counts.get(face.kind) ?? 0) + 1);
  const parts = (['target', 'protected', 'unknown'] as const)
    .filter((kind) => counts.has(kind))
    .map((kind) => `${counts.get(kind)} ${kind}`);
  return `${faces.length} ${faces.length === 1 ? 'face' : 'faces'}: ${parts.join(', ')}`;
}
