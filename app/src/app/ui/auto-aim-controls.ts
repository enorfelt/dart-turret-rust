import { Component, inject } from '@angular/core';
import { AutoAim } from '../aim/auto-aim';

@Component({
  selector: 'app-auto-aim-controls',
  template: `
    @if (autoAim.notice(); as notice) {
      <p class="notice" aria-live="polite">{{ notice }}</p>
    }
    <ul class="buttons" aria-label="Auto-aim">
      <li>
        <button
          type="button"
          [attr.aria-pressed]="autoAim.on()"
          [disabled]="!autoAim.available() && !autoAim.on()"
          (click)="autoAim.toggle()"
        >
          Auto-aim
        </button>
      </li>
      @for (id of autoAim.choices(); track id) {
        <li>
          <button
            type="button"
            [attr.aria-pressed]="id === autoAim.selected()"
            (click)="autoAim.select(id)"
          >
            Follow #{{ id }}
          </button>
        </li>
      }
    </ul>
  `,
  styles: `
    :host {
      display: flex;
      flex-direction: column;
      align-items: center;
      gap: 6px;
    }

    .notice {
      margin: 0;
      padding: 4px 8px;
      border-radius: 6px;
      background: rgb(0 0 0 / 70%);
      font-family: var(--font-label);
      font-size: 1.125rem;
      text-align: center;
    }

    .buttons {
      display: flex;
      flex-wrap: wrap;
      justify-content: center;
      gap: 6px;
      margin: 0;
      padding: 0;
      list-style: none;
    }

    button {
      min-height: 40px;
      padding: 0 14px;
      border: 2px solid var(--panel-raised);
      border-radius: var(--radius-control);
      background: rgb(0 0 0 / 70%);
    }

    button[aria-pressed='true'] {
      border-color: var(--fire);
      color: var(--fire);
    }

    button:disabled {
      opacity: 0.5;
    }
  `,
})
export class AutoAimControls {
  protected readonly autoAim = inject(AutoAim);
}
