# Camera bridge redesign

## Why

The vision camera sits crooked in `camera-bridge`, and the bridge's front wall shows through the cover window. Cause: the lens barrel (6.9 mm) is wider than the bridge's lens slot (5.8 mm), so the lens never enters it; the pocket is 10.4 mm wide for an 8 mm camera and has no back or floor, so the flex cable tips the camera. The tall oval cover window (7 × 11 mm) also exposes the wall above and below the lens.

## Goals

- The camera is held square and still by printed surfaces on every side, lens on the boresight.
- Nothing of the bridge is visible through the cover window; the lens fills it.
- `barrel-vision-mount` (the base) does not need reprinting: same screw positions, same tray.

Non-goals: changing the base, the board position, or the lidar. Anti-goal: anything that loads the 9.5 mm flex cable or pulls it out of its connector.

## Measured camera (user, 2026-11-29)

8 × 8 mm board and lens holder; 5.4 mm from the back of the board to the front of the holder; lens barrel 6.9 mm diameter, standing 3.5 mm proud of the holder; flex leaves the bottom edge, about 9.5 mm to the connector.

## Approaches

- **A. Fitted pocket plus a slide-in back plate held by the cover** (chosen). Only printed surfaces locate the camera; no snap features.
- B. One-piece bridge with flexing clips over the back edge of the camera board. Rejected: clips that small are fragile and depend on the printer's tolerance.
- C. Minimal fix (round hole, narrower pocket, foam behind). Rejected: foam decides how square the camera sits.

## Design

Three printed parts change or are added; the base stays.

- **camera-bridge.** The bar keeps its screw holes at today's `screw_x` (base untouched), but its front edge moves back to 1.6 mm behind the connector's back edge. The pocket is open at the bottom, like the old bridge, so the bridge can be lowered over a camera that is already plugged in and standing upright. The opening between the front wall and the bar is 6.0 mm, against the camera's 5.4 mm. The pocket is the camera's 8 mm plus 0.3 mm wide, and its 5.4 mm plus 0.1 mm deep from the inside of the front wall to the back plate. The front wall is the lens's 3.5 mm plus 0.2 mm thick, so the lens front sits just behind its face. The lens passes through a slot 7.5 mm wide (lens plus 0.3 mm each side), open at the bottom so the lens slides up into it as the bridge comes down. The arch at the top of the slot limits how far the camera can lift to 0.3 mm. A 1.75 mm filament pin through 1.95 mm holes in both side walls, under the front of the camera and 2 mm behind its front face, sets the camera's bottom edge 8 mm above the PCB (lens centre 12 mm, as today), with the pin resting at the bottom of its holes. The pin stays clear of the flex, which runs down at the back of the camera. Vertical grooves in both side walls behind the camera take the plate.
- **camera-plate (new).** A flat plate that slides down the grooves and presses the camera board forward against the front wall. It stops on the groove bottoms about 1.5 mm above the camera's bottom edge, leaving the flex exit free. It is printed flat.
- **vision-cover.** The window becomes round, 7.3 mm (0.2 mm narrower than the slot behind it, so the wall stays hidden), with the existing outward flare, centred on the lens. The raised section follows the front wall, which moves about 2 mm back. Its roof sits 0.5 mm above the plate, so the plate cannot ride up. Everything else stays as it is.

All new dimensions are named entries in `MOUNT`. The camera height, the pocket depth and the window diameter are the tunables to adjust after a test print. The generator's `board_model` gets the measured camera (board, holder, lens, and the flex path from the connector), so the existing overlap check covers the new parts. New checks fail the build if the modelled flex path needs more than the measured cable length, or if the bridge would hit the plugged-in camera, its lens or its flex on the way down.

## Left to the builder

Exact clearances, groove depth and plate thickness; the flex width (assume about 6 mm if it isn't measured); unit tests for the geometry invariants (slot ≥ window ≥ lens, pocket ≥ camera, flex path ≤ cable length, no overlaps), next to the generator in the same style as `hardware/turret-pdb/tools/test_*.py`.

## Assembly

The connector sits under the camera once the bridge is down, so the camera stays plugged in:

1. Plug the flex into the connector (or leave it plugged in), and stand the camera upright, lens forward.
2. Lower the bridge over it, lens up into the slot, and screw the bar down.
3. Lift the camera until the lens touches the top of the slot, push a piece of 1.75 mm filament through the holes in the side walls under it, and trim it flush.
4. Slide the plate down the grooves behind the camera, then fit the cover.

## Changes after approval

- The round lens hole became a slot open at the bottom, and the shelf became a filament pin. Two earlier versions failed: a closed hole, then an open-topped slot over a solid shelf. Both formed a closed ring around the flex's path, and both put a floor over the connector. With a 9.5 mm flex that left no order in which the camera could be fitted. The open-bottom pocket keeps the old bridge's way of mounting: plug in, then lower the bridge over the camera.
- The front wall is 3.7 mm, not 3.3, so the lens front sits behind the wall's face.
