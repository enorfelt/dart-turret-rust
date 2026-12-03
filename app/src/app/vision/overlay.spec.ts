import { VisionBox } from '../protocol/vision-stream';
import {
  OVERLAY_TUNING,
  boxAt,
  chestPoint,
  describeBoxes,
  labelTop,
  placeTorsoMarker,
  toImagePoint,
  torsoHint,
} from './overlay';

const face = (kind: VisionBox['kind']): VisionBox => ({
  track: 1,
  kind,
  confidence: 0,
  x: 100,
  y: 40,
  width: 40,
  height: 60,
});

const person = (x: number, y: number, width: number, height: number): VisionBox => ({
  track: 1,
  kind: 'person',
  confidence: 77,
  x,
  y,
  width,
  height,
});

const FULL_FRAME = {
  chestFraction: 0.3,
  shoulderRatio: 0.5,
  bottomTolerancePx: 2,
  viewBottomFraction: 1,
};

describe('overlay', () => {
  it('puts the torso hint below the face centre', () => {
    expect(torsoHint(face('unknown'))).toEqual({
      x: 120,
      y: 70 + OVERLAY_TUNING.torsoBelowFaceHeights * 60,
    });
  });

  it('keeps a torso marker that fits in the frame where it is', () => {
    expect(placeTorsoMarker(face('unknown'), 320, 240)).toEqual({
      ...torsoHint(face('unknown')),
      offscreen: false,
    });
  });

  it('clamps a torso marker below the frame to the bottom edge', () => {
    const close = { ...face('target'), y: 60, height: 140 };

    expect(placeTorsoMarker(close, 320, 240)).toEqual({
      x: 120,
      y: 240 - OVERLAY_TUNING.edgeMargin,
      offscreen: true,
    });
  });

  it('keeps a clamped torso marker inside the frame sideways', () => {
    const atEdge = { ...face('unknown'), x: 300, width: 40, y: 200 };

    expect(placeTorsoMarker(atEdge, 320, 240).x).toBe(320 - OVERLAY_TUNING.edgeMargin);
  });

  it('puts the label above the box, or inside it at the top edge', () => {
    expect(labelTop(face('unknown'))).toBe(40 - OVERLAY_TUNING.labelHeight);
    expect(labelTop({ ...face('unknown'), y: 4 })).toBe(4);
  });

  it('describes faces for screen readers', () => {
    expect(describeBoxes([])).toBe('no faces');
    expect(describeBoxes([face('unknown')])).toBe('1 face: 1 unknown');
    expect(describeBoxes([face('unknown'), face('target'), face('unknown')])).toBe(
      '3 faces: 1 target, 2 unknown',
    );
  });

  it('puts the chest 0.3 of a full body below its top', () =>
    expect(chestPoint(person(100, 20, 60, 200), 320, 240, FULL_FRAME)).toEqual({ x: 130, y: 80 }));

  it('uses the width for a body cut off at the bottom', () =>
    expect(chestPoint(person(80, 30, 160, 210), 320, 240, FULL_FRAME)).toEqual({ x: 160, y: 110 }));

  it('never goes above 0.3 of a cut-off box', () =>
    expect(chestPoint(person(100, 100, 80, 140), 320, 240, FULL_FRAME)).toEqual({
      x: 140,
      y: 142,
    }));

  it('treats a box ending one row above the frame bottom as cut off', () =>
    expect(chestPoint(person(80, 30, 160, 209), 320, 240, FULL_FRAME)).toEqual({ x: 160, y: 110 }));

  it('treats a box ending two rows above the frame bottom as cut off', () =>
    expect(chestPoint(person(80, 30, 160, 208), 320, 240, FULL_FRAME)).toEqual({ x: 160, y: 110 }));

  it('treats a box ending three rows above the frame bottom as a full body', () =>
    expect(chestPoint(person(80, 27, 160, 210), 320, 240, FULL_FRAME)).toEqual({ x: 160, y: 90 }));

  it('never aims below the bottom of a wide cut-off box', () =>
    expect(chestPoint(person(0, 199, 320, 40), 320, 240, FULL_FRAME)).toEqual({ x: 160, y: 239 }));

  it('treats a box touching the top like a full body', () =>
    expect(chestPoint(person(100, 0, 60, 200), 320, 240, FULL_FRAME)).toEqual({ x: 130, y: 60 }));

  it('treats a body hidden by the barrel as cut off, like the turret', () =>
    expect(chestPoint(person(141, 98, 47, 80), 320, 240)).toEqual({ x: 164.5, y: 133.25 }));

  it('aims a whole body above the barrel at the chest fraction, like the turret', () =>
    expect(chestPoint(person(141, 40, 40, 100), 320, 240)).toEqual({ x: 161, y: 70 }));

  it('describes people', () => {
    expect(describeBoxes([person(0, 0, 1, 1)])).toBe('1 person');
    expect(describeBoxes([person(0, 0, 1, 1), person(5, 5, 1, 1)])).toBe('2 people');
    expect(describeBoxes([face('target'), person(0, 0, 1, 1)])).toBe('1 face: 1 target, 1 person');
  });
});

describe('toImagePoint', () => {
  const rect = { left: 0, top: 0, width: 640, height: 240 };

  it('maps a click through the letterboxed image', () => {
    expect(toImagePoint(320, 120, rect, 320, 240)).toEqual({ x: 160, y: 120 });
    expect(toImagePoint(160, 0, rect, 320, 240)).toEqual({ x: 0, y: 0 });
  });

  it('returns null in the letterbox', () => {
    expect(toImagePoint(50, 120, rect, 320, 240)).toBeNull();
    expect(toImagePoint(600, 120, rect, 320, 240)).toBeNull();
  });

  it('accounts for the element offset and vertical letterboxing', () => {
    const tall = { left: 10, top: 20, width: 320, height: 480 };

    expect(toImagePoint(170, 260, tall, 320, 240)).toEqual({ x: 160, y: 120 });
    expect(toImagePoint(170, 30, tall, 320, 240)).toBeNull();
  });
});

describe('boxAt', () => {
  it('picks the smaller of two nested person boxes', () => {
    const outer = { ...person(0, 0, 200, 200), track: 1 };
    const inner = { ...person(50, 50, 40, 40), track: 2 };

    expect(boxAt([outer, inner], { x: 60, y: 60 })?.track).toBe(2);
    expect(boxAt([inner, outer], { x: 60, y: 60 })?.track).toBe(2);
    expect(boxAt([outer, inner], { x: 150, y: 150 })?.track).toBe(1);
  });

  it('ignores face boxes and empty space', () => {
    expect(boxAt([face('target')], { x: 110, y: 50 })).toBeNull();
    expect(boxAt([person(0, 0, 10, 10)], { x: 50, y: 50 })).toBeNull();
  });
});
