//! Optional SVG view of the actual placed rectangles. DEF y increases upwards.
use rtl2gds_backend::{db::Direction, Placement};
use std::fmt::Write;

pub fn render(p: &Placement) -> String {
    let (d, fp) = (p.design(), p.floorplan());
    let (dw, dh) = (fp.die.0 as f64, fp.die.1 as f64);
    let scale = (900.0 / dw).min(700.0 / dh);
    let (w, h) = (dw * scale, dh * scale);
    let width = (w + 260.0).max(680.0);
    let height = h + 170.0;
    let ox = (width - w) * 0.5;
    let oy = 104.0;
    let sx = |x: i64| ox + x as f64 * scale;
    let sy = |y: i64| oy + h - y as f64 * scale;
    let (mx, my) = fp.origin;
    let mut svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width:.2}" height="{height:.2}" viewBox="0 0 {width:.2} {height:.2}">
<title>{} | Standard cell placement</title>
<rect width="100%" height="100%" fill="#f7f9fc"/>
<g font-family="sans-serif" fill="#12263c">
<text x="36" y="40" font-size="24" font-weight="700">{}   /   Placement</text>
<text x="36" y="68" font-size="15">{} cells   ·   {} nets   ·   {} rows   ·   {} sites per row   ·   Unrouted</text>
<rect x="{ox:.3}" y="{oy:.3}" width="{w:.3}" height="{h:.3}" fill="#fff" stroke="#63788f" stroke-width="1.5"/>
"##,
        d.name,
        d.name,
        d.cells.len(),
        d.nets.len(),
        fp.rows,
        fp.cols
    );
    let rh = d.lib.height as f64 * scale;
    let cw = (fp.cols * d.lib.pitch) as f64 * scale;
    for r in 0..fp.rows {
        let fill = if r % 2 == 0 { "#e9eef6" } else { "#f4f6fa" };
        writeln!(
            svg,
            r#"<rect x="{:.3}" y="{:.3}" width="{cw:.3}" height="{rh:.3}" fill="{fill}"/>"#,
            sx(mx),
            sy(my + (r + 1) * d.lib.height)
        )
        .unwrap();
    }
    if d.lib.pitch as f64 * scale >= 6.0 {
        for i in 0..=fp.cols {
            let x = sx(mx + i * d.lib.pitch);
            writeln!(
                svg,
                r##"<path d="M{x:.3} {:.3}V{:.3}" stroke="#d3dce6" stroke-width=".8"/>"##,
                sy(my),
                sy(fp.die.1 - my)
            )
            .unwrap();
        }
    }
    let colors = ["#136a78", "#415eaa", "#764c94", "#9c5525", "#32744d"];
    for (c, loc) in d.cells.iter().zip(p.locations()) {
        let (x, y) = loc.lower_left(d, fp);
        let (left, top) = (sx(x), sy(y + d.lib.height));
        let width = c.width_sites as f64 * d.lib.pitch as f64 * scale;
        let idx = d.lib.masters.keys().position(|k| k == &c.master).unwrap();
        let color = colors[idx % colors.len()];
        let angle = if loc.row % 2 == 0 { "N" } else { "FS" };
        let stroke = (width.min(rh) * 0.05).min(2.0);
        writeln!(svg,r#"<g class="cell"><title>{} / {} ({x}, {y}) {angle}</title><rect x="{left:.3}" y="{top:.3}" width="{width:.3}" height="{rh:.3}" fill="{color}" stroke="white" stroke-width="{stroke:.3}"/>"#,c.name,c.master).unwrap();
        let size = (width / (c.name.len().max(c.master.len()) as f64 + 1.0) * 1.4)
            .min(15.0)
            .min(rh * 0.3);
        if size >= 8.0 {
            let center = left + width * 0.5;
            let middle = top + rh * 0.5;
            writeln!(svg,r#"<g fill="white"><text text-anchor="middle" x="{center:.2}" y="{:.2}" font-size="{size:.2}" font-weight="700">{}</text><text text-anchor="middle" x="{center:.2}" y="{:.2}" font-size="{:.2}">{}</text></g>"#,middle-size*0.2,c.name,middle+size*1.2,size*0.84,c.master).unwrap();
        }
        svg.push_str("</g>\n");
    }
    let (mut last_l, mut last_r) = (0.0, 0.0);
    for (net, pad) in d.nets.iter().zip(&fp.ports) {
        if let Some((x, y)) = pad {
            let x = sx(*x);
            let y = sy(*y);
            let (anchor, tx, last) = if net.port == Some(Direction::Input) {
                ("end", ox - 15.0, &mut last_l)
            } else {
                ("start", ox + w + 15.0, &mut last_r)
            };
            writeln!(svg,r##"<circle cx="{x:.2}" cy="{y:.2}" r="4" fill="#cb572b"><title>{}</title></circle>"##,net.name).unwrap();
            if (y - *last).abs() > 18.0 && net.name.len() <= 13 {
                writeln!(svg,r#"<text x="{tx:.2}" y="{:.2}" text-anchor="{anchor}" font-size="14">{}</text>"#,y+5.0,net.name).unwrap();
                *last = y;
            }
        }
    }
    let dbu = d.lib.dbu as f64;
    writeln!(svg,r#"<text x="36" y="{:.2}" font-size="14">Die {:.3} × {:.3} µm   ·   Core {:.3} × {:.3} µm   ·   I/O markers enlarged</text></g></svg>"#,
        height-27.0,dw/dbu,dh/dbu,(fp.die.0-2*mx) as f64/dbu,(fp.die.1-2*my) as f64/dbu).unwrap();
    svg
}
