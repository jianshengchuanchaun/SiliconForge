"""Regenerate the public two-cell fixture with gdstk 1.0.0."""
from datetime import datetime
from pathlib import Path
import gdstk

path = Path(__file__).resolve().parents[1] / "examples" / "pair.gds"
path.parent.mkdir(exist_ok=True)
library = gdstk.Library(name="SF_DEMO", unit=1e-6, precision=1e-9)
top = library.new_cell("TOP")
pad = library.new_cell("PAD")
pad.add(gdstk.rectangle((0, 0), (1.2, 0.8), layer=1, datatype=0))
top.add(gdstk.Reference(pad, (-2, 0)), gdstk.Reference(pad, (2, 0)))
top.add(gdstk.rectangle((-1, 0.3), (2.2, 0.5), layer=2, datatype=7))
library.write_gds(path, timestamp=datetime(2025, 1, 1))
print(path)
