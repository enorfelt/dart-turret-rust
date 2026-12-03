import { BoxKind, VisionBox } from '../protocol/vision-stream';

export const OVERLAY_TUNING = {
  torsoBelowFaceHeights: 1.5,
  torsoMarkerRadius: 6,
  crosshairRadius: 10,
  edgeMargin: 8,
  labelHeight: 16,
} as const;

export interface AimPointTuning {
  chestFraction: number;
  shoulderRatio: number;
  bottomTolerancePx: number;
  viewBottomFraction: number;
}

export const AIM_POINT_TUNING: AimPointTuning = {
  chestFraction: 0.3,
  shoulderRatio: 0.75,
  bottomTolerancePx: 6,
  viewBottomFraction: 0.73,
};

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

export function chestPoint(
  box: VisionBox,
  width: number,
  height: number,
  tuning: AimPointTuning = AIM_POINT_TUNING,
): Point {
  const fromHeight = tuning.chestFraction * box.height;
  const visibleBottom = tuning.viewBottomFraction * height;
  const touchesBottom = box.y + box.height + tuning.bottomTolerancePx >= visibleBottom;
  const offset = touchesBottom
    ? Math.max(Math.min(tuning.shoulderRatio * box.width, box.height), fromHeight)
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

export interface ClientRect {
  left: number;
  top: number;
  width: number;
  height: number;
}

export function toImagePoint(
  clientX: number,
  clientY: number,
  rect: ClientRect,
  imageWidth: number,
  imageHeight: number,
): Point | null {
  const scale = Math.min(rect.width / imageWidth, rect.height / imageHeight);
  if (!(scale > 0)) return null;
  const x = (clientX - rect.left - (rect.width - imageWidth * scale) / 2) / scale;
  const y = (clientY - rect.top - (rect.height - imageHeight * scale) / 2) / scale;
  return x < 0 || y < 0 || x > imageWidth || y > imageHeight ? null : { x, y };
}

export function boxAt(boxes: readonly VisionBox[], point: Point): VisionBox | null {
  let best: VisionBox | null = null;
  for (const box of boxes) {
    const inside =
      box.kind === 'person' &&
      point.x >= box.x &&
      point.x <= box.x + box.width &&
      point.y >= box.y &&
      point.y <= box.y + box.height;
    if (inside && (best === null || box.width * box.height < best.width * best.height)) {
      best = box;
    }
  }
  return best;
}
