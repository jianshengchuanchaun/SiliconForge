"""Deterministic public GDSII fixtures. No third-party design data."""
from pathlib import Path
from datetime import datetime
import math
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / ".local" / "klayout"))
import klayout.db as db
import gdstk


def make_matrix():
    layout = db.Layout()
    layout.dbu = 0.001
    top = layout.create_cell("CHIP")
    unit = layout.create_cell("TILE")
    group = layout.create_cell("BLOCK")
    active = layout.layer(10, 3)
    wire = layout.layer(11, 4)
    label = layout.layer(12, 5)
    def points(*xy):
        return [db.Point(x, y) for x, y in xy]
    unit.shapes(active).insert(db.Polygon(points(
        (-50, -30), (360, -30), (320, 90), (130, 90), (130, 230), (-50, 230))))
    unit.shapes(active).insert(db.Polygon(points((20, 20), (85, 55), (20, 70))))
    unit.shapes(active).insert(db.Box(50, 120, 90, 140))
    unit.shapes(wire).insert(db.Path(points((-90, 0), (60, 0), (60, 300)), 40))
    unit.shapes(wire).insert(db.Path(points((70, 110), (200, 110)), 30, 15, 15, True))
    unit.shapes(wire).insert(db.Path(points((220, 130), (410, 130)), 60, 30, 30))
    unit.shapes(wire).insert(db.Path(points((-40, -70), (300, -70)), 24, 18, 32))
    text = db.Text("PIN_A", db.Trans(1, True, 75, 230), 150, 2)
    text.halign = db.Text.HAlignCenter
    text.valign = db.Text.VAlignBottom
    unit.shapes(label).insert(text)
    top.shapes(label).insert(db.Text("Top 02", db.Trans(-300, -500)))
    for i in range(8):
        group.insert(db.CellInstArray(unit.cell_index(),
                     db.Trans(i % 4, i >= 4, (i % 4)*1200, (i // 4)*1800)))
    top.insert(db.CellInstArray(group.cell_index(), db.Trans(1, True, 750, -200),
               db.Vector(0, 5200), db.Vector(3600, 0), 3, 2))
    top.insert(db.CellInstArray(unit.cell_index(), db.Trans(3, False, -2500, 900),
               db.Vector(-900, 200), db.Vector(120, 1300), 2, 3))
    opts = db.SaveLayoutOptions()
    opts.gds2_libname = "SF_MATRIX"
    opts.gds2_write_timestamps = False
    opts.gds2_resolve_skew_arrays = False
    layout.write(str(ROOT / "examples" / "matrix.gds"), opts)


def make_angles():
    lib = gdstk.Library(name="SF_ANGLES", unit=1e-6, precision=1e-9)
    top = lib.new_cell("ANGLES")
    tip = lib.new_cell("TIP")
    tip.add(gdstk.Polygon([(-0.4, -0.4), (0.4, -0.4), (0.0, 0.4)], layer=21, datatype=2))
    tip.add(gdstk.FlexPath([(-0.1, 0.1), (0.1, -0.1)], 0.04, simple_path=True, layer=22))
    tip.add(gdstk.Label("theta", (0, 0.1), anchor="se", layer=23, texttype=6,
                        rotation=math.pi / 2, magnification=1.25, x_reflection=True))
    top.add(gdstk.Reference(tip, (0, 0), rotation=math.pi/4, x_reflection=True))
    top.add(gdstk.Reference(tip, (2, -1), rotation=-math.pi/6, magnification=1.5))
    top.add(gdstk.Reference(tip, (-3, 0), columns=2, rows=3, spacing=(1.2, 1.4),
                            x_reflection=True, rotation=math.pi/2))
    lib.write_gds(ROOT / "examples" / "angles.gds", timestamp=datetime(2025, 1, 1))


def make_tagged():
    layout = db.Layout()
    layout.dbu = 0.001
    pins = layout.create_cell("PINS")
    mark = layout.create_cell("MARK")
    layer = layout.layer(31, 0)
    line = layout.layer(32, 1)
    label = layout.layer(33, 2)
    box = mark.shapes(layer).insert(db.Box(0, 0, 80, 50))
    box.set_property(1, "BOX")
    box.set_property(2, "corner")
    tri = mark.shapes(layer).insert(db.Polygon([db.Point(0, 90), db.Point(40, 160), db.Point(80, 90)]))
    tri.set_property(3, "TRI")
    path = mark.shapes(line).insert(db.Path([db.Point(40, 20), db.Point(40, 110)], 20))
    path.set_property(4, "wire")
    text = mark.shapes(label).insert(db.Text("A", db.Trans(20, 20)))
    text.set_property(5, "label")
    ref = pins.insert(db.CellInstArray(mark.cell_index(), db.Trans(2, True, 0, -200)))
    ref.set_property(6, "single")
    array = pins.insert(db.CellInstArray(mark.cell_index(), db.Trans(0, 0),
                        db.Vector(250, 0), db.Vector(0, 0), 4, 1))
    array.set_property(7, "strip")
    opts = db.SaveLayoutOptions()
    opts.gds2_libname = "SF_TAGGED"
    opts.gds2_write_timestamps = False
    layout.write(str(ROOT / "examples" / "tagged.gds"), opts)


if __name__ == "__main__":
    make_matrix()
    make_angles()
    make_tagged()
