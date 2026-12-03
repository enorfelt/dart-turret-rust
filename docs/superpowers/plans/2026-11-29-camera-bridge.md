# Camera Bridge Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the vision node's camera bridge with a fitted pocket, shelf, U-slot and slide-in back plate, and give the cover a round window on the lens.

**Architecture:** All geometry stays in `hardware/vision-mount/vision_mount.py` (manifold3d CSG, dimensions in `MOUNT`). Layout functions return numbers so the tests can check them without building meshes. The existing overlap `check()` covers the new plate and the measured camera model.

**Tech Stack:** Python 3.12, manifold3d, numpy, unittest; run with `hardware/turret-pdb/tools/.venv/bin/python`.

**Spec:** `docs/superpowers/specs/2026-11-29-camera-bridge-design.md`

## Global Constraints

- `barrel-vision-mount` geometry must not change: `screw_x()` stays −153.7, and `base()` output is unchanged.
- Camera: board 8.0, depth 5.4, lens Ø6.9 × 3.5 proud, flex 9.5 long, width 6.0 (assumed).
- Camera bottom 8.0 above the PCB top; lens centre 12.0 above the PCB top.
- U-slot 7.5 wide; window Ø7.3; the front wall is lens length + 0.2 thick.
- The plate top sits 0.5 below the cover roof (`hump_gap` + `cover_gap`).
- No code comments unless the code looks wrong but is not.

## Review Focus

- Flex too short for a raised camera: raising `cam_bottom` must make `main()` exit with a flex-length problem, not write STLs.
- Cover offset: the window must stay inside the slot (slot − window ≥ 0.2), or the wall shows again.
- The shelf must not reach the flex's vertical run (shelf back < flex x − 0.5).
- The plate must not be able to fall into the flex exit: groove floor ≥ camera bottom + 1.5.
- Base reprint by accident: `base()` volume is unchanged against the current generator (17.3 cm³ with the source STL).

---

### Task 1: New camera layout, bridge, plate and cover, with tests

**Files:**
- Modify: `hardware/vision-mount/vision_mount.py`
- Create: `hardware/vision-mount/test_vision_mount.py`

**Interfaces (produced):**
- `cam_x(m) -> dict` with keys `back` (board back face x), `front` (holder front x = visor back), `lens_front`, `flex` (vertical flex run x), `plate` (front, back).
- `cam_levels(m) -> dict` with keys `bottom`, `centre`, `top` (absolute y).
- `flex_length(m) -> float`: horizontal run from the connector's back edge to the flex x, plus the vertical run from the connector entry (PCB top + 1.1) to the camera bottom.
- `bridge_x(m)` keeps its keys (`visor_front`, `visor_back`, `bar`) and adds `shelf_back`, `groove` (x0, x1) and `wall_back`.
- `plate(m) -> Manifold`; `main()` writes `camera-plate.stl`.
- `check(parts, board)` additionally reports `flex needs X mm, cable is Y mm` when `flex_length(m) > m["cam_cable"]`.

- [ ] **Step 1: Write the failing tests** in `test_vision_mount.py`:
  - `test_screws_unchanged`: `screw_x() == -153.7` (places=6).
  - `test_slot_hides_wall`: `slot_w - window_d >= 0.2` and `window_d > lens_d`.
  - `test_pocket_fits_camera`: pocket width − `cam_board` in (0, 0.5]; pocket depth − `cam_depth` in (0, 0.3].
  - `test_lens_behind_wall_face`: `cam_x()["lens_front"] > bridge_x()["visor_front"]`.
  - `test_window_on_lens`: the cover window centre y == `cam_levels()["centre"]` == PCB top + 12.0.
  - `test_shelf_clear_of_flex`: `bridge_x()["shelf_back"] < cam_x()["flex"] - 0.5`.
  - `test_plate_captured`: plate top == visor top; cover roof inside − plate top == 0.5; groove floor ≥ camera bottom + 1.5.
  - `test_flex_fits` / `test_raised_camera_rejected`: `flex_length(MOUNT) <= 9.5`; with `cam_bottom` 12.0, `check()` returns a problem mentioning `flex`.
  - `test_parts_clear`: `check({"camera-bridge": bridge(), "camera-plate": plate(), "vision-cover": cover()}, board_model()) == []`.
  - `test_base_unchanged` (skip without `tmp/Turret_FlyWheel_Canon_IRSpeed.stl`): `base()` volume equals the value recorded from the current generator before any change.

- [ ] **Step 2: Run, expect failures** — `cd hardware/vision-mount && ../turret-pdb/tools/.venv/bin/python -m unittest test_vision_mount`.

- [ ] **Step 3: Implement** in `vision_mount.py`:
  - `MOUNT`: replace `bar_l`, `bar_gap`, `cam_w`, `cam_side_clear`, `cam_pocket`, `lens_slot`, `lens_flare`, `window`, `window_flare` with `screw_off` 4.5, `bar_gap` 1.6, `bar_back` 8.5, `cam_board` 8.0, `cam_depth` 5.4, `cam_clear` 0.1, `cam_side_clear` 0.15, `cam_back` 1.0 (board back behind the connector edge), `cam_bottom` 8.0, `lens_d` 6.9, `lens_l` 3.5, `lens_recess` 0.2, `slot_w` (rename the pin-slot key to `pin_slot_w`) 7.5, `cam_cable` 9.5, `cable_w` 6.0, `flex_in` 0.55 (flex run x ahead of the board back), `flex_entry` 1.1, `shelf_gap` 1.5, `plate_t` 2.0, `plate_clear` 0.15, `groove_d` 0.8, `plate_above` 1.5, `window_d` 7.3, `window_flare` 1.0. Keep `cam_side_t` 2.0, `visor_top`, `bar_t`.
  - The bridge is the bar (from flex + `bar_gap` to flex + `bar_back`) + the front wall + side walls from the front wall to the groove back + 1.2 + the shelf (pocket width, from the visor back to `cam_x()["back"] - shelf_gap`, from the bridge underside to the camera bottom), minus the U-slot (from the lens centre up through the top, with a semicircle at the bottom), the grooves and the screw clearances.
  - The plate is width pocket + 2·(`groove_d` − `plate_clear`), thickness `plate_t` − 2·`plate_clear`, from the groove floor to the visor top. It is printed flat (written as modelled; the slicer orients it).
  - Cover: a round window `window_d` with a conical flare, on the lens axis, at `hump_front`.
  - `board_model`: the camera block (8 × 8 × 5.4), the lens cylinder, a vertical flex strip at `cam_x()["flex"]` from `flex_entry` to the camera bottom, and a horizontal strip into the connector.

- [ ] **Step 4: Run tests, expect pass**, then run the generator: `../turret-pdb/tools/.venv/bin/python vision_mount.py`. Expect four parts printed, `barrel-vision-mount` at the same volume as before.

- [ ] **Step 5: Commit** `vision_mount.py`, `test_vision_mount.py`, the spec and this plan.

---

### Revision: filament pin instead of shelf

The shelf and the open-topped slot made the bridge impossible to fit over a plugged-in camera (see the spec's "Changes after approval"). This replaces the shelf parts of Task 1:

- `MOUNT`: drop `shelf_gap`; add `pin_d` 1.75, `pin_hole` 1.95, `pin_x` 2.0 (behind the holder's front face).
- `bridge_x()` replaces `shelf_back` with `pin` (pin x). `pin_y(m) -> float` gives the hole centre, so that a pin resting at the bottom of the hole has its top at the camera's bottom. `pin(m) -> Manifold` models the trimmed pin, for the overlap check only.
- The slot is cut from below the bridge up to the lens centre, with the arch above.
- `lowering_overlap(m) -> float`: the volume of the bridge that intersects the camera, lens and vertical flex run, each swept 40 mm down. `check()` reports a `lowering` problem above 0.01 mm³.
- Tests: `test_pin_under_holder_clear_of_flex`, `test_pin_sets_camera_height`, `test_arch_limits_lift`, `test_bridge_lowers_over_plugged_camera`, `test_lowering_check_bites` (a 6.5 mm slot must fail).
