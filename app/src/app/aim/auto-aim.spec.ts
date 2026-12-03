import { TestBed } from '@angular/core/testing';
import { FakeTurretLink, IDLE_STATE } from '../link/fake-turret-link';
import { TURRET_LINK } from '../link/turret-link';
import { Turret } from '../turret/turret';
import { FakeVisionLink } from '../vision/fake-vision-link';
import { VISION_LINK } from '../vision/vision-link';
import { STALE_AFTER_MS, Vision } from '../vision/vision';
import { AutoAim } from './auto-aim';

const frameWith = (...tracks: number[]) => [
  ...[0x02, 0x01, 0x02, 0x00, 0x40, 0x01, 0xf0, 0x00, tracks.length],
  ...tracks.flatMap((track) => [track, 0x03, 0x4d, 0x32, 0x00, 0x3c, 0x00, 0x50, 0x00, 0x50, 0x00]),
  0xff,
  0xd8,
];
const withFlags = (flags: number, selected = 0xff) => [
  ...IDLE_STATE.slice(0, 1),
  flags,
  ...IDLE_STATE.slice(2, 12),
  selected,
  0,
];
const VISION_UP = 0b1110;
const AUTO_AIM_ON = 0b11110;
const TARGET_LOST = [0x06, 0x04];
const MOVE_FAILED = [0x05];

const settle = async () => {
  await vi.advanceTimersByTimeAsync(0);
};

describe('AutoAim', () => {
  let turretLink: FakeTurretLink;
  let visionLink: FakeVisionLink;

  async function create(): Promise<{ autoAim: AutoAim; vision: Vision }> {
    TestBed.configureTestingModule({
      providers: [
        { provide: TURRET_LINK, useValue: turretLink },
        { provide: VISION_LINK, useValue: visionLink },
      ],
    });
    const autoAim = TestBed.inject(AutoAim);
    const vision = TestBed.inject(Vision);
    await TestBed.inject(Turret).connect();
    vision.connect();
    return { autoAim, vision };
  }

  beforeEach(() => {
    vi.useFakeTimers();
    turretLink = new FakeTurretLink();
    visionLink = new FakeVisionLink();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it('selects the only person when toggled on', async () => {
    const { autoAim } = await create();
    turretLink.notifyState(withFlags(VISION_UP));
    visionLink.send(frameWith(4));

    expect(autoAim.available()).toBe(true);
    autoAim.toggle();
    await settle();

    expect(turretLink.written).toEqual([[0x07, 1, 4]]);
  });

  it('turns on without a selection when two people are visible', async () => {
    const { autoAim } = await create();
    turretLink.notifyState(withFlags(VISION_UP));
    visionLink.send(frameWith(4, 5));

    autoAim.toggle();
    await settle();
    turretLink.notifyState(withFlags(AUTO_AIM_ON));

    expect(turretLink.written).toEqual([[0x07, 1, 0xff]]);
    expect(autoAim.on()).toBe(true);
    expect(autoAim.notice()).toBe('Tap a person');
  });

  it('turns off when toggled while on', async () => {
    const { autoAim } = await create();
    turretLink.notifyState(withFlags(AUTO_AIM_ON, 4));
    visionLink.send(frameWith(4));

    expect(autoAim.selected()).toBe(4);
    expect(autoAim.notice()).toBeNull();
    autoAim.toggle();
    await settle();

    expect(turretLink.written).toEqual([[0x07, 0, 0xff]]);
  });

  it('offers each person to follow only while on with several people in view', async () => {
    const { autoAim } = await create();
    turretLink.notifyState(withFlags(VISION_UP));
    visionLink.send(frameWith(4, 5));
    expect(autoAim.choices()).toEqual([]);

    turretLink.notifyState(withFlags(AUTO_AIM_ON));
    expect(autoAim.choices()).toEqual([4, 5]);

    visionLink.send(frameWith(4));
    expect(autoAim.choices()).toEqual([]);
  });

  it('sends nothing for a selection while off', async () => {
    const { autoAim } = await create();
    turretLink.notifyState(withFlags(VISION_UP));
    visionLink.send(frameWith(7));

    autoAim.select(7);
    await settle();

    expect(turretLink.written).toEqual([]);
  });

  it('selects a tapped person while on', async () => {
    const { autoAim } = await create();
    turretLink.notifyState(withFlags(AUTO_AIM_ON));
    visionLink.send(frameWith(7));

    autoAim.select(7);
    await settle();

    expect(turretLink.written).toEqual([[0x07, 1, 7]]);
  });

  it('is unavailable without the vision link or a live video', async () => {
    const { autoAim } = await create();
    turretLink.notifyState(withFlags(0b110));
    visionLink.send(frameWith(4));
    expect(autoAim.available()).toBe(false);

    turretLink.notifyState(withFlags(VISION_UP));
    expect(autoAim.available()).toBe(true);
    visionLink.drop();
    expect(autoAim.available()).toBe(false);
  });

  it('is unavailable while the video is stale', async () => {
    const { autoAim } = await create();
    turretLink.notifyState(withFlags(VISION_UP));
    visionLink.send(frameWith(4));
    expect(autoAim.available()).toBe(true);

    await vi.advanceTimersByTimeAsync(STALE_AFTER_MS + 250);

    expect(autoAim.available()).toBe(false);
  });

  it('turns off once when the video goes stale and again only after a new episode', async () => {
    const { autoAim } = await create();
    turretLink.notifyState(withFlags(AUTO_AIM_ON, 4));
    visionLink.send(frameWith(4));
    expect(autoAim.on()).toBe(true);

    await vi.advanceTimersByTimeAsync(STALE_AFTER_MS + 500);
    expect(turretLink.written).toEqual([[0x07, 0, 0xff]]);

    await vi.advanceTimersByTimeAsync(1000);
    expect(turretLink.written).toEqual([[0x07, 0, 0xff]]);

    turretLink.notifyState(withFlags(VISION_UP));
    await vi.advanceTimersByTimeAsync(250);
    turretLink.notifyState(withFlags(AUTO_AIM_ON));
    await vi.advanceTimersByTimeAsync(250);
    expect(turretLink.written).toHaveLength(2);
  });

  it('turns off when the video is lost', async () => {
    const { autoAim } = await create();
    turretLink.notifyState(withFlags(AUTO_AIM_ON, 4));
    visionLink.send(frameWith(4));
    visionLink.drop();

    await vi.advanceTimersByTimeAsync(250);

    expect(autoAim.on()).toBe(true);
    expect(turretLink.written).toEqual([[0x07, 0, 0xff]]);
  });

  it('shows target lost for two seconds', async () => {
    const { autoAim } = await create();
    turretLink.notifyState(withFlags(AUTO_AIM_ON));
    visionLink.send(frameWith(4, 5));

    turretLink.notifyEvent(TARGET_LOST);
    await vi.advanceTimersByTimeAsync(250);
    expect(autoAim.notice()).toBe('Target lost');

    await vi.advanceTimersByTimeAsync(2000);
    expect(autoAim.notice()).toBe('Tap a person');
  });

  it('does not show target lost when the event scrolls out of the log', async () => {
    const { autoAim } = await create();
    turretLink.notifyState(withFlags(AUTO_AIM_ON));
    visionLink.send(frameWith(4, 5));
    turretLink.notifyEvent(TARGET_LOST);
    await vi.advanceTimersByTimeAsync(2250);
    expect(autoAim.notice()).toBe('Tap a person');

    for (let i = 0; i < 60; i++) turretLink.notifyEvent(MOVE_FAILED);
    await vi.advanceTimersByTimeAsync(250);

    expect(autoAim.notice()).toBe('Tap a person');
  });

  it('clears target lost when auto-aim turns off', async () => {
    const { autoAim } = await create();
    turretLink.notifyState(withFlags(AUTO_AIM_ON));
    visionLink.send(frameWith(4, 5));
    turretLink.notifyEvent(TARGET_LOST);
    await vi.advanceTimersByTimeAsync(250);
    expect(autoAim.notice()).toBe('Target lost');

    turretLink.notifyState(withFlags(VISION_UP));
    await vi.advanceTimersByTimeAsync(250);
    turretLink.notifyState(withFlags(AUTO_AIM_ON));

    expect(autoAim.notice()).toBe('Tap a person');
  });

  it('ignores a target lost event that arrived before it existed', async () => {
    turretLink = new FakeTurretLink();
    const { autoAim } = await create();
    turretLink.notifyState(withFlags(AUTO_AIM_ON, 4));
    await vi.advanceTimersByTimeAsync(250);

    expect(autoAim.notice()).toBeNull();
  });

  it('reads off after a reconnect with auto-aim off', async () => {
    const { autoAim } = await create();
    turretLink.notifyState(withFlags(AUTO_AIM_ON, 4));
    expect(autoAim.on()).toBe(true);

    turretLink.drop();
    expect(autoAim.on()).toBe(false);
    turretLink.initialState = withFlags(VISION_UP);
    await TestBed.inject(Turret).reconnect();

    expect(autoAim.on()).toBe(false);
    expect(autoAim.selected()).toBeNull();
  });
});
