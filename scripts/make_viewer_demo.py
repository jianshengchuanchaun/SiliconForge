"""Original IC-style geometry for the viewer. No PDK, connectivity or rules."""
from pathlib import Path
import sys
ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / ".local" / "klayout"))
import klayout.db as db

layout = db.Layout()
layout.dbu = 0.001
top, tile, contact = [layout.create_cell(n) for n in ("ARRAY_CORE", "FINGER_BANK", "CUT")]
layers = [layout.layer(i,0) for i in [1,2,3,4,5,6,7]]
active, poly, metal, upper, via, pin, guard = layers


def box(cell, layer, x, y, w, h):
    cell.shapes(layer).insert(db.Box(x, y, x+w, y+h))


def wire(layer, width, *pts):
    top.shapes(layer).insert(db.Path([db.Point(*p) for p in pts], width, width//2, width//2))


def array(cell, master, x, y, nx, ny, dx, dy):
    cell.insert(db.CellInstArray(master.cell_index(), db.Trans(x,y),
                db.Vector(dx,0),db.Vector(0,dy),nx,ny))


box(contact, via, 0, 0, 70, 70)
box(tile, active, 0, 0, 2660, 1300)
box(tile, active, 0, 1830, 2660, 900)
for i in range(7):
    x=90+390*i
    box(tile, metal, x, -90 if i%2 else 130, 140, 1220)
    box(tile, metal, x, 1780 if i%2 else 2000, 140, 840)
    array(tile, contact, x+35, 200, 1, 5, 0, 205)
    array(tile, contact, x+35, 2020, 1, 3, 0, 205)
    if i<6:
        box(tile, poly, x+210, -130, 112, 3000)
        box(tile, metal, x+166, 1440, 200, 160)
        box(tile, via, x+233, 1480, 70, 70)
for y in (-140,1210,1720,2700):
    box(tile,metal,0,y,2660,150)
box(tile,upper,-100,1450,2860,130)
array(top,tile,1600,1500,3,2,3700,3900)
for x in (950,4780,8480,12250):
    wire(upper,160,(x,1100),(x,8350))
    for y in (3015,6915):
        wire(upper,120,(x-340,y),(x+320,y))
        box(top, via,x-55,y-55,110,110)
for y in (880,4730,8550):
    wire(metal,250,(680,y),(12540,y))
    for x in (900,2500,4700,6500,8400,10500,12200):
        array(top,contact,x,y-35,3,1,100,0)
for y in (500,8990):
    wire(upper,180,(760,y),(12450,y))
for y in (0,9420):
    box(top,guard,0,y,13200,180)
for x in (0,13020):
    box(top,guard,x,180,180,9240)
    array(top,contact,x+55,300,1,45,0,205)
for x in (0,13200):
    for y in (2550,6440):
        left = -800 if x==0 else 13200
        box(top,upper,left,y,800,800)
        box(top,metal,left+95,y+95,610,610)
        array(top,contact,left+150,y+150,4,4,140,140)
for text,x,y in [("IN_A",900,2300),("IN_B",900,6190),("OUT_A",12150,2300),
                 ("OUT_B",12150,6190),("VDD",6600,8550),("VSS",6600,880)]:
    label=db.Text(text,db.Trans(x,y),245,0)
    label.halign = db.Text.HAlignCenter
    label.valign = db.Text.VAlignCenter
    top.shapes(pin).insert(label)
opts = db.SaveLayoutOptions()
opts.gds2_libname = "FORGE_DEMO"
opts.gds2_write_timestamps = False
layout.write(str(ROOT/"examples"/"array-core.gds"),opts)
print(layout.top_cell().bbox())
