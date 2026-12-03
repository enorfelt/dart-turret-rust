import { TestBed } from '@angular/core/testing';
import { FakeTurretLink, IDLE_STATE } from '../link/fake-turret-link';
import { TURRET_LINK } from '../link/turret-link';
import { Turret } from '../turret/turret';
import { FakeVisionLink } from '../vision/fake-vision-link';
import { Vision } from '../vision/vision';
import { VISION_LINK } from '../vision/vision-link';
import { AutoAimControls } from './auto-aim-controls';

const frameWith = (...tracks: number[]) => [
  ...[0x02, 0x01, 0x02, 0x00, 0x40, 0x01, 0xf0, 0x00, tracks.length],
  ...tracks.flatMap((track) => [track, 0x03, 0x4d, 0x32, 0x00, 0x3c, 0x00, 0x50, 0x00, 0x50, 0x00]),
  0xff,
  0xd8,
];
const autoAimOn = (selected = 0xff) => [
  ...IDLE_STATE.slice(0, 1),
  0b11110,
  ...IDLE_STATE.slice(2, 12),
  selected,
  0,
];

describe('AutoAimControls', () => {
  let turretLink: FakeTurretLink;
  let visionLink: FakeVisionLink;

  async function render() {
    TestBed.configureTestingModule({
      imports: [AutoAimControls],
      providers: [
        { provide: TURRET_LINK, useValue: turretLink },
        { provide: VISION_LINK, useValue: visionLink },
      ],
    });
    await TestBed.inject(Turret).connect();
    TestBed.inject(Vision).connect();
    const fixture = TestBed.createComponent(AutoAimControls);
    await fixture.whenStable();
    return fixture;
  }

  const followButtons = (host: HTMLElement) =>
    [...host.querySelectorAll('button')].filter((b) => b.textContent?.trim().startsWith('Follow'));

  beforeEach(() => {
    turretLink = new FakeTurretLink();
    visionLink = new FakeVisionLink();
  });

  it('follows a person picked from the keyboard-reachable list', async () => {
    const fixture = await render();
    const host: HTMLElement = fixture.nativeElement;
    turretLink.notifyState(autoAimOn());
    visionLink.send(frameWith(4, 5));
    await fixture.whenStable();

    const buttons = followButtons(host);
    expect(buttons.map((b) => b.textContent?.trim())).toEqual(['Follow #4', 'Follow #5']);
    buttons[1].click();
    await fixture.whenStable();

    expect(turretLink.written).toEqual([[0x07, 1, 5]]);
  });

  it('marks the followed person as pressed', async () => {
    const fixture = await render();
    const host: HTMLElement = fixture.nativeElement;
    turretLink.notifyState(autoAimOn(5));
    visionLink.send(frameWith(4, 5));
    await fixture.whenStable();

    expect(followButtons(host).map((b) => b.getAttribute('aria-pressed'))).toEqual([
      'false',
      'true',
    ]);
  });

  it('shows no list while auto-aim is off or with one person in view', async () => {
    const fixture = await render();
    const host: HTMLElement = fixture.nativeElement;
    visionLink.send(frameWith(4, 5));
    await fixture.whenStable();
    expect(followButtons(host)).toEqual([]);

    turretLink.notifyState(autoAimOn());
    visionLink.send(frameWith(4));
    await fixture.whenStable();
    expect(followButtons(host)).toEqual([]);
  });

  it('turns auto-aim on from its button, choosing the only person in view', async () => {
    const fixture = await render();
    const host: HTMLElement = fixture.nativeElement;
    turretLink.notifyState([...IDLE_STATE.slice(0, 1), 0b01110, ...IDLE_STATE.slice(2)]);
    visionLink.send(frameWith(4));
    await fixture.whenStable();

    const toggle = [...host.querySelectorAll('button')].find(
      (b) => b.textContent?.trim() === 'Auto-aim',
    );
    expect(toggle?.disabled).toBe(false);
    toggle?.click();
    await fixture.whenStable();

    expect(turretLink.written).toEqual([[0x07, 1, 4]]);
  });
});
