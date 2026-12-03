import { DestroyRef, Service, computed, inject, signal } from '@angular/core';
import { Turret } from '../turret/turret';
import { Vision, isStale } from '../vision/vision';

const POLL_MS = 250;
const TARGET_LOST_NOTICE_MS = 2000;

@Service()
export class AutoAim {
  private readonly turret = inject(Turret);
  private readonly vision = inject(Vision);
  private readonly now = signal(performance.now());
  private readonly lostAt = signal<number | null>(null);
  private lastLostId = this.newestLostId();
  private offSent = false;

  readonly available = computed(
    () =>
      this.turret.connected() &&
      this.turret.state()?.visionLink === true &&
      this.vision.connection() === 'live' &&
      !isStale(this.vision.receivedAt(), this.now()),
  );
  readonly on = computed(() => this.turret.state()?.autoAim === true);
  readonly selected = computed(() => this.turret.state()?.selectedTrack ?? null);
  private readonly people = computed(() =>
    (this.vision.frame()?.boxes ?? [])
      .filter((box) => box.kind === 'person')
      .map((box) => box.track),
  );
  readonly choices = computed(() => (this.on() && this.people().length > 1 ? this.people() : []));
  readonly notice = computed(() => {
    if (!this.on()) return null;
    const lostAt = this.lostAt();
    if (lostAt !== null && this.now() - lostAt < TARGET_LOST_NOTICE_MS) return 'Target lost';
    return this.selected() === null ? 'Tap a person' : null;
  });

  constructor() {
    const poll = setInterval(() => this.poll(), POLL_MS);
    inject(DestroyRef).onDestroy(() => clearInterval(poll));
  }

  toggle(): void {
    if (this.on()) {
      this.turret.setAutoAim(false, null);
    } else if (this.available()) {
      const people = this.people();
      this.turret.setAutoAim(true, people.length === 1 ? people[0] : null);
    }
  }

  select(track: number): void {
    if (this.on()) this.turret.setAutoAim(true, track);
  }

  private poll(): void {
    const now = performance.now();
    this.now.set(now);
    this.noteTargetLost(now);
    if (!this.on()) {
      this.offSent = false;
      this.lostAt.set(null);
      return;
    }
    const videoBad = this.vision.connection() !== 'live' || isStale(this.vision.receivedAt(), now);
    if (videoBad && !this.offSent) {
      this.offSent = true;
      this.turret.setAutoAim(false, null);
    }
  }

  private noteTargetLost(now: number): void {
    const id = this.newestLostId();
    if (id === this.lastLostId) return;
    this.lastLostId = id;
    if (id !== null) this.lostAt.set(now);
  }

  private newestLostId(): number | null {
    return this.turret.events().find((logged) => logged.event.kind === 'target-lost')?.id ?? null;
  }
}
