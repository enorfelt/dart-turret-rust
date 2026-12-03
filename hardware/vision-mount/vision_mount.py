import os
import sys

import numpy as np
from manifold3d import Manifold, Mesh, OpType

SEGMENTS = 96
OpAdd = OpType.Add

MOUNT = {
    "axis_y": 16.9,
    "axis_z": 0.72,
    "bore_d": 16.6,
    "back_x": -127.8,
    "sleeve_front_x": -150.8,
    "riser_y": 20.0,
    "riser_half": 8.0,
    "board_w": 28.0,
    "board_l": 51.0,
    "antenna": 5.6,
    "antenna_gap": 2.3,
    "pcb_t": 1.6,
    "pcb_bottom": 37.0,
    "header_h": 2.5,
    "row_half": 12.7,
    "pitch": 2.54,
    "pins": 20,
    "first_pin": 1.0,
    "pin_slot_w": 1.6,
    "slot_margin": 0.8,
    "dupont": (3.2, 3.4),
    "floor_t": 2.0,
    "front_margin": 3.5,
    "side_clear": 0.25,
    "wall_t": 1.6,
    "window_half": 9.5,
    "rail_half_w": 2.75,
    "skirt_t": 1.6,
    "skirt_bottom": 28.0,
    "ledge_h": 1.0,
    "screw_d": 2.8,
    "screw_depth": 9.0,
    "screw_head_h": 3.0,
    "shield_h": 3.1,
    "shield_gap": 0.3,
    "connector_back": 22.5,
    "screw_off": 4.5,
    "bar_gap": 1.6,
    "bar_back": 8.5,
    "bar_t": 3.0,
    "clear_d": 3.4,
    "cam_board": 8.0,
    "cam_depth": 5.4,
    "cam_back": 1.0,
    "cam_bottom": 8.0,
    "cam_clear": 0.1,
    "cam_side_clear": 0.15,
    "cam_side_t": 2.0,
    "lens_d": 6.9,
    "lens_l": 3.5,
    "lens_recess": 0.2,
    "slot_w": 7.5,
    "cam_cable": 9.5,
    "cable_w": 6.0,
    "flex_in": 0.55,
    "flex_entry": 1.1,
    "pin_d": 1.75,
    "pin_hole": 1.95,
    "pin_x": 2.0,
    "plate_t": 2.0,
    "plate_clear": 0.15,
    "plate_above": 1.5,
    "groove_d": 0.8,
    "groove_wall": 1.2,
    "visor_top": 19.0,
    "usb_h": 3.2,
    "cover_t": 1.6,
    "cover_side_t": 1.8,
    "cover_clear": 0.2,
    "cover_gap": 0.5,
    "deck_chamfer": 2.5,
    "ramp": 9.0,
    "hump_gap": 0.3,
    "hump_chamfer": 2.0,
    "hump_tail": 8.0,
    "window_d": 7.3,
    "window_flare": 1.0,
    "vents": 4,
    "vent": (1.6, 3.2, 10.5, 18.0),
    "vent_back": 5.0,
    "usb_open": True,
    "mouth_half": 12.5,
    "detents": (-182.0, -164.0, -140.0),
    "detent": (8.0, 0.5, 31.5),
}


def load_stl(path):
    with open(path, "rb") as f:
        data = f.read()
    n = int.from_bytes(data[80:84], "little")
    dt = np.dtype([("n", "<f4", 3), ("v", "<f4", (3, 3)), ("a", "<u2")])
    tris = np.frombuffer(data[84:84 + n * 50], dtype=dt)["v"].reshape(-1, 3).astype(np.float64)
    verts, idx = np.unique(np.round(tris, 5), axis=0, return_inverse=True)
    m = Manifold(Mesh(vert_properties=verts.astype(np.float32), tri_verts=idx.reshape(-1, 3).astype(np.uint32)))
    if m.status().name != "NoError":
        sys.exit(f"{path}: not a closed mesh ({m.status().name})")
    return m


def write_stl(path, m):
    mesh = m.to_mesh()
    v = np.asarray(mesh.vert_properties)[:, :3]
    t = np.asarray(mesh.tri_verts)
    tri = v[t]
    n = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
    n /= np.maximum(np.linalg.norm(n, axis=1, keepdims=True), 1e-12)
    rec = np.zeros(len(t), dtype=[("n", "<f4", 3), ("v", "<f4", (3, 3)), ("a", "<u2")])
    rec["n"] = n
    rec["v"] = tri
    with open(path, "wb") as f:
        f.write(b"vision mount".ljust(80, b" "))
        f.write(len(t).to_bytes(4, "little"))
        f.write(rec.tobytes())


def box(x0, x1, y0, y1, z0, z1):
    return Manifold.cube((x1 - x0, y1 - y0, z1 - z0)).translate((x0, y0, z0))


def xcyl(y, z, x0, x1, d):
    return Manifold.cylinder(x1 - x0, d / 2, d / 2, SEGMENTS).rotate((0.0, 90.0, 0.0)).translate((x0, y, z))


def zcyl(x, y, z0, z1, d):
    return Manifold.cylinder(z1 - z0, d / 2, d / 2, SEGMENTS).translate((x, y, z0))


def ycyl(x, z, y0, y1, d):
    return Manifold.cylinder(y1 - y0, d / 2, d / 2, SEGMENTS).rotate((-90.0, 0.0, 0.0)).translate((x, y0, z))


def levels(m=MOUNT):
    pcb_top = m["pcb_bottom"] + m["pcb_t"]
    floor_top = m["pcb_bottom"] - m["header_h"]
    return {
        "pcb_top": pcb_top,
        "floor_top": floor_top,
        "floor_bottom": floor_top - m["floor_t"],
        "bridge": pcb_top + m["shield_h"] + m["shield_gap"],
    }


def board_x(m=MOUNT):
    rear = m["back_x"] - m["antenna_gap"] - m["antenna"]
    return {"rear": rear, "front": rear - m["board_l"]}


def tray_extent(m=MOUNT):
    inner = m["board_w"] / 2 + m["side_clear"]
    boss = inner + 2 * m["rail_half_w"]
    skirt = boss + m["skirt_t"]
    cover_in = skirt + m["cover_clear"]
    return {
        "inner": inner,
        "wall": inner + m["wall_t"],
        "screw": inner + m["rail_half_w"],
        "boss": boss,
        "skirt": skirt,
        "cover_in": cover_in,
        "cover_out": cover_in + m["cover_side_t"],
    }


def x_front(m=MOUNT):
    return board_x(m)["front"] - m["front_margin"]


def bar_x(m=MOUNT):
    flex = board_x(m)["rear"] - m["connector_back"]
    return flex, flex + m["bar_gap"], flex + m["bar_back"]


def screw_x(m=MOUNT):
    return bar_x(m)[0] + m["screw_off"]


def cam_x(m=MOUNT):
    back = bar_x(m)[0] + m["cam_back"]
    front = back - m["cam_depth"]
    p0 = back + m["cam_clear"]
    return {
        "back": back,
        "front": front,
        "lens_front": front - m["lens_l"],
        "flex": back - m["flex_in"],
        "plate": (p0, p0 + m["plate_t"]),
    }


def cam_levels(m=MOUNT):
    bottom = levels(m)["pcb_top"] + m["cam_bottom"]
    return {"bottom": bottom, "centre": bottom + m["cam_board"] / 2, "top": bottom + m["cam_board"]}


def flex_length(m=MOUNT):
    return cam_x(m)["flex"] - bar_x(m)[0] + m["cam_bottom"] - m["flex_entry"]


def window_centre(m=MOUNT):
    return cam_levels(m)["centre"]


def pin_y(m=MOUNT):
    return cam_levels(m)["bottom"] - m["pin_d"] + m["pin_hole"] / 2


def plate_y(m=MOUNT):
    return cam_levels(m)["bottom"] + m["plate_above"], levels(m)["pcb_top"] + m["visor_top"]


def pin_xs(m=MOUNT):
    front = board_x(m)["front"]
    return [front + m["first_pin"] + i * m["pitch"] for i in range(m["pins"])]


def base(original, m=MOUNT):
    lv = levels(m)
    zc = m["axis_z"]
    e = tray_extent(m)
    xf = x_front(m) + m["cover_t"]
    xb = m["back_x"]
    fb, ft, pt = lv["floor_bottom"], lv["floor_top"], lv["pcb_top"]
    sx = screw_x(m)

    def sym(x0, x1, y0, y1, a, b):
        return [box(x0, x1, y0, y1, zc + a, zc + b), box(x0, x1, y0, y1, zc - b, zc - a)]

    solid = [
        original,
        box(m["sleeve_front_x"], xb, m["riser_y"], fb + 0.01, zc - m["riser_half"], zc + m["riser_half"])
        - xcyl(m["axis_y"], zc, m["sleeve_front_x"] - 1, xb + 1, m["bore_d"]),
        box(xf, xb, fb, ft, zc - e["skirt"], zc + e["skirt"]),
        box(xb - m["cover_t"], xb, fb, lv["bridge"], zc - e["skirt"], zc + e["skirt"]),
    ]
    solid += sym(xf, xb, fb, pt, e["inner"], e["wall"])
    solid += sym(sx - 6.0, xb, fb, lv["bridge"], e["inner"], e["boss"])
    solid += sym(xf, xb, m["skirt_bottom"], pt, e["boss"], e["skirt"])
    solid += sym(xf, xb, m["skirt_bottom"], m["skirt_bottom"] + m["ledge_h"], e["skirt"], e["cover_out"])
    dl, dh, dy = m["detent"]
    for x in m["detents"]:
        for s in (-1, 1):
            flat = box(x - dl / 2, x + dl / 2, dy - 1.5, dy + 1.5, 0, 0.01)
            tip = box(x - dl / 2, x + dl / 2, dy - 0.3, dy + 0.3, 0, dh)
            ridge = Manifold.batch_hull([flat, tip])
            if s < 0:
                ridge = ridge.mirror((0, 0, 1))
            solid.append(ridge.translate((0, 0, zc + s * e["skirt"])))
    body = Manifold.batch_boolean(solid, OpAdd)

    cuts = [box(xf + 3.0, m["sleeve_front_x"] - 1.5, fb - 1, ft + 1, zc - m["window_half"], zc + m["window_half"])]
    xs = pin_xs(m)
    sw = m["pin_slot_w"]
    dw, dlen = m["dupont"]
    for s in (-1, 1):
        zr = zc + s * m["row_half"]
        cuts.append(box(xs[0] - m["slot_margin"], xs[-1] + m["slot_margin"], fb - 1, ft + 1, zr - sw / 2, zr + sw / 2))
        cuts.append(box(xs[0] - dlen / 2, xs[0] + dlen / 2, fb - 1, ft + 1, zr - dw / 2, zr + dw / 2))
        cuts.append(ycyl(sx, zc + s * e["screw"], lv["bridge"] - m["screw_depth"], lv["bridge"] + 1, m["screw_d"]))
    return body - Manifold.batch_boolean(cuts, OpAdd)


def bridge_x(m=MOUNT):
    cx = cam_x(m)
    _, b0, b1 = bar_x(m)
    p0, p1 = cx["plate"]
    groove = (p0 - m["plate_clear"], p1 + m["plate_clear"])
    return {
        "visor_front": cx["front"] - m["lens_l"] - m["lens_recess"],
        "visor_back": cx["front"],
        "bar": (b0, b1),
        "pin": cx["front"] + m["pin_x"],
        "groove": groove,
        "wall_back": groove[1] + m["groove_wall"],
    }


def bridge_half(m=MOUNT):
    pocket = m["cam_board"] / 2 + m["cam_side_clear"]
    return pocket, pocket + m["cam_side_t"]


def bridge(m=MOUNT):
    lv = levels(m)
    zc = m["axis_z"]
    e = tray_extent(m)
    bxs = bridge_x(m)
    b0, b1 = bxs["bar"]
    y0 = lv["bridge"]
    top = lv["pcb_top"] + m["visor_top"]
    pocket, side = bridge_half(m)
    vf, vb, wb = bxs["visor_front"], bxs["visor_back"], bxs["wall_back"]

    parts = [
        box(b0, b1, y0, y0 + m["bar_t"], zc - e["boss"], zc + e["boss"]),
        box(vf, vb, y0, top, zc - side, zc + side),
        box(vf, wb, y0, top, zc - side, zc - pocket),
        box(vf, wb, y0, top, zc + pocket, zc + side),
    ]
    body = Manifold.batch_boolean(parts, OpAdd)

    yc = cam_levels(m)["centre"]
    w = m["slot_w"]
    cuts = [
        box(vf - 1, vb + 1, y0 - 1, yc, zc - w / 2, zc + w / 2),
        xcyl(yc, zc, vf - 1, vb + 1, w),
        zcyl(bxs["pin"], pin_y(m), zc - side - 1, zc + side + 1, m["pin_hole"]),
    ]
    g0, g1 = bxs["groove"]
    gy = plate_y(m)[0]
    for s in (-1, 1):
        z0, z1 = sorted((zc + s * (pocket - 0.01), zc + s * (pocket + m["groove_d"])))
        cuts.append(box(g0, g1, gy, top + 1, z0, z1))
        cuts.append(ycyl(screw_x(m), zc + s * e["screw"], y0 - 1, y0 + m["bar_t"] + 1, m["clear_d"]))
    return body - Manifold.batch_boolean(cuts, OpAdd)


def pin(m=MOUNT):
    _, side = bridge_half(m)
    zc = m["axis_z"]
    y = pin_y(m) - (m["pin_hole"] - m["pin_d"]) / 2
    return zcyl(bridge_x(m)["pin"], y, zc - side, zc + side, m["pin_d"])


def lowering_overlap(m=MOUNT):
    cx, cl = cam_x(m), cam_levels(m)
    zc = m["axis_z"]
    hc, hf = m["cam_board"] / 2, m["cable_w"] / 2
    drop = 40.0
    shapes = [
        box(cx["front"], cx["back"], cl["bottom"], cl["top"], zc - hc, zc + hc),
        xcyl(cl["centre"], zc, cx["lens_front"], cx["front"] + 0.01, m["lens_d"]),
        box(cx["flex"] - 0.15, cx["flex"] + 0.15, levels(m)["pcb_top"] + m["flex_entry"], cl["bottom"], zc - hf, zc + hf),
    ]
    swept = Manifold.batch_boolean([Manifold.batch_hull([s, s.translate((0, -drop, 0))]) for s in shapes], OpAdd)
    return (bridge(m) ^ swept).volume()


def plate(m=MOUNT):
    zc = m["axis_z"]
    pocket, _ = bridge_half(m)
    p0, p1 = cam_x(m)["plate"]
    y0, y1 = plate_y(m)
    half = pocket + m["groove_d"] - m["plate_clear"]
    return box(p0, p1, y0, y1, zc - half, zc + half)


def cprism(x0, x1, y0, y1, zc, half, c, front=True):
    a = box(x0 + (c if front else 0.0), x1, y0, y1, zc - half + c, zc + half - c)
    b = box(x0, x1, y0, y1 - c, zc - half, zc + half)
    return Manifold.batch_hull([a, b])


def cover_heights(m=MOUNT):
    lv = levels(m)
    t = m["cover_t"]
    return {
        "front": lv["pcb_top"] + m["usb_h"] + m["cover_gap"] + t,
        "rear": lv["bridge"] + m["bar_t"] + m["screw_head_h"] + m["cover_gap"] + t,
        "hump": lv["pcb_top"] + m["visor_top"] + m["cover_gap"] + t,
    }


def cover_shape(m, inset):
    zc = m["axis_z"]
    e = tray_extent(m)
    h = cover_heights(m)
    bxs = bridge_x(m)
    t = m["cover_t"] if inset else 0.0
    side = (e["cover_out"] - e["cover_in"]) if inset else 0.0
    y0 = 0.0 if inset else m["skirt_bottom"] + m["ledge_h"]
    xf = x_front(m)
    xb = m["back_x"]
    shrink = 1.4 if inset else 0.0
    c = m["deck_chamfer"] - shrink
    hump_front = bxs["visor_front"] - m["hump_gap"] - m["cover_t"]
    hump_back = bxs["bar"][1] + m["hump_gap"] + m["cover_t"]
    _, side_half = bridge_half(m)
    hump_half = side_half + m["hump_gap"] + m["cover_t"]
    w = e["cover_out"] - side
    ramp_end = hump_front + m["ramp"]

    front_deck = cprism(xf + t, hump_front, y0, h["front"] - t, zc, w, c)
    deck = front_deck + Manifold.batch_hull([
        cprism(hump_front - 0.01, hump_front, y0, h["front"] - t, zc, w, c, front=False),
        cprism(ramp_end, xb - t, y0, h["rear"] - t, zc, w, c, front=False),
    ])
    hc = m["hump_chamfer"] - shrink
    hump = Manifold.batch_hull([
        cprism(hump_front + t, hump_back - t, y0, h["hump"] - t, zc, hump_half - t, hc),
        box(hump_back + m["hump_tail"], hump_back + m["hump_tail"] + 0.01, y0, h["rear"] - t - 0.5,
            zc - hump_half + t, zc + hump_half - t),
    ])
    return deck + hump, hump_front


def cover(m=MOUNT):
    lv = levels(m)
    zc = m["axis_z"]
    e = tray_extent(m)
    h = cover_heights(m)
    t = m["cover_t"]
    outer, hump_front = cover_shape(m, False)
    inner, _ = cover_shape(m, True)
    body = outer - inner
    xb = m["back_x"]
    xf = x_front(m)

    wd, yc, f = m["window_d"], window_centre(m), m["window_flare"]
    hole = xcyl(yc, zc, hump_front - 1, hump_front + t + 1, wd)
    flare = Manifold.batch_hull([
        xcyl(yc, zc, hump_front + t * 0.5, hump_front + t * 0.5 + 0.01, wd),
        xcyl(yc, zc, hump_front - 0.01, hump_front, wd + 2 * f),
    ])
    cuts = [hole, flare, box(xb - t - 1, xb + 1, 0, lv["bridge"] + 0.3, zc - e["cover_in"], zc + e["cover_in"])]

    vw, vp, vz0, vz1 = m["vent"]
    for i in range(m["vents"]):
        x = xb - m["vent_back"] - i * vp
        for s in (-1, 1):
            z0, z1 = sorted((zc + s * vz0, zc + s * vz1))
            cuts.append(Manifold.batch_hull([
                ycyl(x, z0 + vw / 2, h["rear"] - 5, h["rear"] + 1, vw),
                ycyl(x, z1 - vw / 2, h["rear"] - 5, h["rear"] + 1, vw),
            ]))
    if m["usb_open"]:
        cuts.append(box(xf - 1, xf + t + 1, lv["floor_top"], h["front"] - t, zc - m["mouth_half"], zc + m["mouth_half"]))
    dl, dh, dy = m["detent"]
    for x in m["detents"]:
        for s in (-1, 1):
            z0, z1 = sorted((zc + s * (e["cover_in"] - 0.1), zc + s * (e["cover_in"] + dh + 0.3)))
            cuts.append(box(x - dl / 2 - 0.5, x + dl / 2 + 0.5, dy - 1.2, dy + 1.2, z0, z1))
    return body - Manifold.batch_boolean(cuts, OpAdd)


def board_model(m=MOUNT):
    lv = levels(m)
    bx = board_x(m)
    zc = m["axis_z"]
    hw = m["board_w"] / 2
    pcb = box(bx["front"], bx["rear"], m["pcb_bottom"], lv["pcb_top"], zc - hw, zc + hw)
    module = box(bx["rear"] - 20.0, bx["rear"] + m["antenna"], lv["pcb_top"], lv["pcb_top"] + m["shield_h"], zc - 9, zc + 9)
    headers = [box(bx["front"], bx["rear"], lv["floor_top"], m["pcb_bottom"], zc + s * m["row_half"] - 1.27,
                   zc + s * m["row_half"] + 1.27) for s in (-1, 1)]
    pins = [box(x - 0.32, x + 0.32, lv["floor_top"] - 6.0, lv["pcb_top"] + 1.5, zc + s * m["row_half"] - 0.32,
                zc + s * m["row_half"] + 0.32) for x in pin_xs(m) for s in (-1, 1)]
    flex = bar_x(m)[0]
    connector = box(flex - 6.0, flex, lv["pcb_top"], lv["pcb_top"] + 2.2, zc - 8.5, zc + 8.5)
    usb = [box(bx["front"] - 0.5, bx["front"] + 7.5, lv["pcb_top"], lv["pcb_top"] + 3.2, zc + s * 5.5 - 4.5,
               zc + s * 5.5 + 4.5) for s in (-1, 1)]
    cx, cl = cam_x(m), cam_levels(m)
    hc, hf = m["cam_board"] / 2, m["cable_w"] / 2
    cam = box(cx["front"], cx["back"], cl["bottom"], cl["top"], zc - hc, zc + hc)
    lens = xcyl(cl["centre"], zc, cx["lens_front"], cx["front"] + 0.01, m["lens_d"])
    entry = lv["pcb_top"] + m["flex_entry"]
    flex_up = box(cx["flex"] - 0.15, cx["flex"] + 0.15, entry - 0.15, cl["bottom"] + 0.5, zc - hf, zc + hf)
    flex_in = box(flex - 1.0, cx["flex"] + 0.15, entry - 0.15, entry + 0.15, zc - hf, zc + hf)
    return Manifold.batch_boolean([pcb, module, connector, cam, lens, flex_up, flex_in] + headers + pins + usb, OpAdd)


def check(parts, board_m, m=MOUNT):
    problems = []
    if flex_length(m) > m["cam_cable"]:
        problems.append(f"flex needs {flex_length(m):.1f} mm, cable is {m['cam_cable']:.1f} mm")
    if "camera-bridge" in parts and lowering_overlap(m) > 0.01:
        problems.append(f"camera-bridge hits the plugged-in camera while lowering ({lowering_overlap(m):.2f} mm3)")
    named = dict(parts, board=board_m)
    names = list(named)
    for i, a in enumerate(names):
        for b in names[i + 1:]:
            v = (named[a] ^ named[b]).volume()
            if v > 0.05:
                problems.append(f"{a}/{b} overlap {v:.2f} mm3")
    for name, part in parts.items():
        if part.status().name != "NoError" or part.num_vert() == 0:
            problems.append(f"{name}: bad mesh")
    return problems


def main(src, out, m=MOUNT):
    original = load_stl(src)
    parts = {
        "barrel-vision-mount": base(original, m),
        "camera-bridge": bridge(m),
        "camera-plate": plate(m),
        "vision-cover": cover(m),
    }
    board = board_model(m)
    problems = check(dict(parts, pin=pin(m)), board, m)
    if problems:
        sys.exit("\n".join(problems))
    os.makedirs(out, exist_ok=True)
    for name, part in parts.items():
        write_stl(os.path.join(out, f"{name}.stl"), part)
        print(f"{name}: {part.volume() / 1000:.1f} cm3, genus {part.genus()}")
    write_stl(os.path.join(out, "preview-board.stl"), board)


if __name__ == "__main__":
    here = os.path.dirname(os.path.abspath(__file__))
    root = os.path.dirname(os.path.dirname(here))
    src = sys.argv[1] if len(sys.argv) > 1 else os.path.join(root, "tmp", "Turret_FlyWheel_Canon_IRSpeed.stl")
    main(src, sys.argv[2] if len(sys.argv) > 2 else os.path.join(here, "out"))
