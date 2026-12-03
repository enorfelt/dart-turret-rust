import { VisionBox } from '../protocol/vision-stream';
import {
  OVERLAY_TUNING,
  chestPoint,
  describeBoxes,
  labelTop,
  placeTorsoMarker,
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
    expect(chestPoint(person(100, 20, 60, 200), 320, 240)).toEqual({ x: 130, y: 80 }));

  it('uses the width for a body cut off at the bottom', () =>
    expect(chestPoint(person(80, 30, 160, 210), 320, 240)).toEqual({ x: 160, y: 110 }));

  it('never goes above 0.3 of a cut-off box', () =>
    expect(chestPoint(person(100, 100, 80, 140), 320, 240)).toEqual({ x: 140, y: 142 }));

  it('treats a box touching the top like a full body', () =>
    expect(chestPoint(person(100, 0, 60, 200), 320, 240)).toEqual({ x: 130, y: 60 }));

  it('describes people', () => {
    expect(describeBoxes([person(0, 0, 1, 1)])).toBe('1 person');
    expect(describeBoxes([person(0, 0, 1, 1), person(5, 5, 1, 1)])).toBe('2 people');
    expect(describeBoxes([face('target'), person(0, 0, 1, 1)])).toBe('1 face: 1 target, 1 person');
  });
});
