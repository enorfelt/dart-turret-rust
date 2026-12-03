import os
import unittest

import vision_mount as vm

M = vm.MOUNT
HERE = os.path.dirname(os.path.abspath(__file__))
SOURCE = os.path.join(os.path.dirname(os.path.dirname(HERE)), "tmp", "Turret_FlyWheel_Canon_IRSpeed.stl")


class Layout(unittest.TestCase):
    def test_screws_unchanged(self):
        self.assertAlmostEqual(vm.screw_x(), -153.7, places=6)

    def test_slot_hides_wall(self):
        self.assertGreaterEqual(M["slot_w"] - M["window_d"], 0.2 - 1e-9)
        self.assertGreater(M["window_d"], M["lens_d"])

    def test_pocket_fits_camera(self):
        pocket, _ = vm.bridge_half()
        width = 2 * pocket - M["cam_board"]
        self.assertGreater(width, 0)
        self.assertLessEqual(width, 0.5)
        depth = vm.cam_x()["plate"][0] - vm.bridge_x()["visor_back"] - M["cam_depth"]
        self.assertGreater(depth, 0)
        self.assertLessEqual(depth, 0.3)

    def test_lens_behind_wall_face(self):
        self.assertGreater(vm.cam_x()["lens_front"], vm.bridge_x()["visor_front"])

    def test_window_on_lens(self):
        pcb_top = vm.levels()["pcb_top"]
        self.assertAlmostEqual(vm.cam_levels()["centre"], pcb_top + 12.0)
        self.assertAlmostEqual(vm.window_centre(), vm.cam_levels()["centre"])

    def test_pin_under_holder_clear_of_flex(self):
        x = vm.bridge_x()["pin"]
        self.assertGreater(x - M["pin_hole"] / 2, vm.cam_x()["front"])
        self.assertLess(x + M["pin_hole"] / 2, vm.cam_x()["flex"] - 0.5)

    def test_pin_sets_camera_height(self):
        self.assertAlmostEqual(vm.pin_y() - M["pin_hole"] / 2 + M["pin_d"], vm.cam_levels()["bottom"])
        self.assertGreater(M["pin_hole"], M["pin_d"])

    def test_arch_limits_lift(self):
        play = (M["slot_w"] - M["lens_d"]) / 2
        self.assertGreater(play, 0)
        self.assertLessEqual(play, 0.35)

    def test_bridge_lowers_over_plugged_camera(self):
        self.assertLess(vm.lowering_overlap(), 1e-3)

    def test_lowering_check_bites(self):
        m = dict(M, slot_w=6.5, window_d=6.3)
        problems = vm.check({"camera-bridge": vm.bridge(m)}, vm.board_model(m), m)
        self.assertTrue(any("lowering" in p for p in problems), problems)

    def test_plate_captured(self):
        top = vm.levels()["pcb_top"] + M["visor_top"]
        self.assertAlmostEqual(vm.plate_y()[1], top)
        roof = vm.cover_heights()["hump"] - M["cover_t"]
        self.assertAlmostEqual(roof - vm.plate_y()[1], 0.5)
        self.assertGreaterEqual(vm.plate_y()[0], vm.cam_levels()["bottom"] + 1.5 - 1e-9)

    def test_flex_fits(self):
        self.assertLessEqual(vm.flex_length(), M["cam_cable"])

    def test_raised_camera_rejected(self):
        m = dict(M, cam_bottom=12.0)
        problems = vm.check({"camera-bridge": vm.bridge(m)}, vm.board_model(m), m)
        self.assertTrue(any("flex" in p for p in problems), problems)


class Parts(unittest.TestCase):
    def test_parts_clear(self):
        parts = {"camera-bridge": vm.bridge(), "camera-plate": vm.plate(), "vision-cover": vm.cover(), "pin": vm.pin()}
        self.assertEqual(vm.check(parts, vm.board_model()), [])

    @unittest.skipUnless(os.path.exists(SOURCE), "source STL not in tmp/")
    def test_base_unchanged(self):
        self.assertAlmostEqual(vm.base(vm.load_stl(SOURCE)).volume(), 17333.535236403517, places=3)


if __name__ == "__main__":
    unittest.main()
