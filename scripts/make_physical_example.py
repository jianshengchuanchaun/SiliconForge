"""Generate a public, pin-only stream library for the small adder. No PDK assets."""
from pathlib import Path
from hashlib import sha256
import argparse
import json
import re
import klayout.db as db

def make(source, out):
    out.mkdir(exist_ok=True, parents=True)
    layout = db.Layout()
    layout.dbu = 0.001
    m1 = layout.layer(10, 0)
    pin = layout.layer(10, 1)
    frame = layout.layer(90, 0)
    ident = layout.layer(90, 1)
    lef = (source / "tiny.lef").read_text(encoding="utf8")
    from decimal import Decimal
    def dbu(s):
        v = Decimal(s)*1000
        assert int(v) == v
        return int(v)
    for name, body in re.findall(r"(?ms)^MACRO\s+(\w+)\s+(.*?)^END \1\s*$", lef):
        cell = layout.create_cell(name)
        w, h = [dbu(x) for x in re.search(r"SIZE ([\d.]+) BY ([\d.]+)",body).groups()]
        # An outline distinguishes the footprint from electrical geometry.
        for x1,y1,x2,y2 in [(0,0,w,10),(0,h-10,w,h),(0,10,10,h-10),(w-10,10,w,h-10)]:
            cell.shapes(frame).insert(db.Box(x1,y1,x2,y2))
        cell.shapes(ident).insert(db.Text(name,w//3,h//2))
        for p,coords in re.findall(r"(?s)PIN\s+(\w+).*?RECT\s+([\d. ]+)\s*;",body):
            rect = db.Box(*[dbu(x) for x in coords.split()])
            cell.shapes(m1).insert(rect)
            cell.shapes(pin).insert(db.Text(p,rect.center().x,rect.center().y))
        assert cell.shapes(pin).size() == 3
    assert layout.cells() == 3
    options=db.SaveLayoutOptions()
    options.gds2_write_timestamps=False
    dst=out/"tiny-cells.gds"
    layout.write(str(dst),options)
    files=["tiny.lef","tiny.v","route.json"]
    for filename in files:
        (out/filename).write_bytes((source/filename).read_bytes().replace(b"\r\n",b"\n"))
    cfg=dict(schema="siliconforge.stream.v1",purpose="demo",
             layers={"M1":[10,0],"V1":[11,0],"M2":[12,0],"V2":[13,0],"M3":[14,0]},
             pin_text=[10,1],die=None,library_sha256=sha256(dst.read_bytes()).hexdigest(),
             route_sha256=sha256((out/"route.json").read_bytes()).hexdigest())
    plan=dict(schema="siliconforge.implementation.v1", netlist="tiny.v",lef="tiny.lef",
              library="tiny-cells.gds",route="route.json",stream="stream.json",utilization=65)
    for filename,data in [("stream.json",cfg),("project.json",plan)]:
        (out/filename).write_text(json.dumps(data, indent=2)+"\n",encoding="utf8",newline="\n")
    print("Wrote a synthetic pin-access example",out)

if __name__=="__main__":
    p=argparse.ArgumentParser()
    p.add_argument("source",type=Path,help="Path to RTL2GDS/backend/examples")
    p.add_argument("out",type=Path,help="Destination for the synthetic example")
    args=p.parse_args()
    make(args.source,args.out)
