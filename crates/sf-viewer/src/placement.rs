//! Screen-only visualization of this backend's placement DEF subset.
//! Abstract LEF extents are not layout geometry or signoff inputs.
use super::{ACCENT, App, CANVAS, COLORS, Camera, Color32, egui};
use egui::{Align2, FontId, Rect, Stroke, StrokeKind};
use std::{collections::BTreeMap, io::Read, path::Path};
struct Block {
    text: String,
    pos: [f64; 2],
    end: [f64; 2],
    color: Color32,
}
pub(super) struct Preview {
    blocks: Vec<Block>,
    die: [f64; 2],
    name: String,
    view: Camera,
    fit: bool,
}
fn read(path: &Path) -> Result<String, String> {
    let mut text = String::new();
    let n = std::fs::File::open(path)
        .and_then(|f| f.take(32 * 1024 * 1024 + 1).read_to_string(&mut text))
        .map_err(|e| e.to_string())?;
    if n > 32 * 1024 * 1024 {
        return Err("Placement preview exceeds 32 MiB".into());
    }
    Ok(text)
}
fn number(x: &str) -> Result<f64, String> {
    x.parse::<f64>()
        .ok()
        .filter(|x| x.is_finite() && *x >= 0. && *x <= 1e12)
        .ok_or("Invalid physical coordinate".into())
}
fn parse(def: &str, lef: &str) -> Result<Preview, String> {
    let cleaned = lef
        .lines()
        .map(|s| s.split('#').next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join(" ")
        .replace(';', " ; ");
    let mut macros = BTreeMap::new();
    let tokens: Vec<_> = cleaned.split_whitespace().collect();
    let mut mac = None;
    for t in tokens.windows(4) {
        if t[0] == "MACRO" {
            mac = Some(t[1]);
        }
        if t[0] == "SIZE"
            && t[2] == "BY"
            && let Some(name) = mac.take()
        {
            let wh = [number(t[1])?, number(t[3])?];
            if wh.contains(&0.) || macros.insert(name, (wh, macros.len())).is_some() {
                return Err("Invalid LEF macro".into());
            }
        }
    }
    let mut blocks = Vec::new();
    let mut die = [0.; 2];
    let mut units = 0.;
    let mut components = false;
    let mut name = String::new();
    let mut count = 0;
    for line in def.lines() {
        let words: Vec<_> = line.split_whitespace().collect();
        match words.as_slice() {
            ["DESIGN", id, ";"] => name = id.to_string(),
            ["UNITS", "DISTANCE", "MICRONS", n, ";"] => units = number(n)?,
            ["DIEAREA", "(", "0", "0", ")", "(", x, y, ")", ";"] if units > 0. => {
                die = [number(x)? / units, number(y)? / units]
            }
            ["COMPONENTS", n, ";"] => {
                components = true;
                count = n.parse::<usize>().map_err(|_| "Invalid count")?;
            }
            ["END", "COMPONENTS"] => components = false,
            [
                "-",
                id,
                master,
                "+",
                "PLACED",
                "(",
                x,
                y,
                ")",
                orientation @ ("N" | "FS"),
                ";",
            ] if components && units > 0. => {
                let ([w, h], idx) = *macros
                    .get(master)
                    .ok_or_else(|| format!("Missing LEF macro {master}"))?;
                let pos = [number(x)? / units, number(y)? / units];
                let end = [pos[0] + w, pos[1] + h];
                if (0..2).any(|i| end[i] > die[i] + 1e-8) {
                    return Err("Placement falls outside DIEAREA.".into());
                }
                let [r, g, b] = COLORS[idx % COLORS.len()];
                blocks.push(Block {
                    text: format!("{id}  {master}  {orientation}"),
                    pos,
                    end,
                    color: Color32::from_rgb(r, g, b),
                });
            }
            _ if components && !words.is_empty() => {
                return Err("Unsupported DEF component record.".into());
            }
            _ => {}
        }
    }
    if name.is_empty()
        || count == 0
        || count != blocks.len()
        || components
        || die.contains(&0.)
        || !def.trim_end().ends_with("END DESIGN")
    {
        return Err("Incomplete backend placement.".into());
    }
    Ok(Preview {
        blocks,
        die,
        name,
        view: Camera::default(),
        fit: true,
    })
}
impl App {
    pub(super) fn load_placement(&mut self, path: &Path, lef: &Path) {
        match read(path).and_then(|def| parse(&def, &read(lef)?)) {
            Ok(model) => self.placement = Some(model),
            Err(e) => self.error = Some(e),
        }
    }
    pub(super) fn placement_window(&mut self, ctx: &egui::Context) {
        let Some(m) = &mut self.placement else {
            return;
        };
        let mut open = true;
        egui::Window::new("Backend  /  Placed DEF").open(&mut open).default_size([800.,535.]).show(ctx,|ui|{
            ui.horizontal_wrapped(|ui|{
                ui.colored_label(crate::theme::color(ui, ACCENT),&m.name);
                ui.label(format!("{} instances   ·   {:.3} × {:.3} µm",m.blocks.len(),m.die[0],m.die[1]));
                if ui.button("Fit").clicked(){m.fit=true;}
            });
            ui.small("LEF footprints only. No routing or device geometry. Load the physical GDS for verification.");
            let (rect,response)=ui.allocate_exact_size(ui.available_size(),egui::Sense::click_and_drag());
            let p=ui.painter_at(rect);
            p.rect_filled(rect,0.,CANVAS);
            if m.fit {
                m.view.center=m.die.map(|v|v*0.5);
                m.view.zoom=(0.9*(rect.width() as f64/m.die[0]).min(rect.height() as f64/m.die[1])).max(1e-9);
            }
            if let Some(pos)=response.hover_pos(){
                let dy=ui.input(|i|i.smooth_scroll_delta.y);
                if dy!=0.{m.fit=false;m.view.zoom_at(rect,pos,(dy as f64*0.004).exp());}
            }
            if response.dragged(){m.fit=false;m.view.pan(response.drag_delta());}
            let screen=|a,b|Rect::from_two_pos(m.view.screen(rect,a),m.view.screen(rect,b));
            p.rect_stroke(screen([0.,0.],m.die),0.,Stroke::new(1.2_f32,ACCENT),StrokeKind::Inside);
            let mut hover=None;
            for b in &m.blocks {
                let r=screen(b.pos,b.end);
                if !r.intersects(rect){continue;}
                let active=response.hover_pos().is_some_and(|xy|r.contains(xy));
                p.rect_filled(r.shrink(0.8),1.,b.color.gamma_multiply(if active{1.}else{0.74}));
                if r.width()>b.text.len() as f32*6.8 && r.height()>14.{
                    p.text(r.center(),Align2::CENTER_CENTER,&b.text,FontId::monospace(11.),CANVAS);
                }
                if active{hover=Some(format!("{}   ({:.4}, {:.4}) µm",b.text,b.pos[0],b.pos[1]));}
            }
            if let Some(label)=hover {response.on_hover_text(label);}
        });
        if !open {
            self.placement = None;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn placement_is_a_separate_read_only_view() {
        let def = "DESIGN toy ;\nUNITS DISTANCE MICRONS 2000 ;\nDIEAREA ( 0 0 ) ( 4000 6000 ) ;\nCOMPONENTS 1 ;\n- a BUF + PLACED ( 500 2000 ) FS ;\nEND COMPONENTS\nEND DESIGN";
        let lef = "MACRO BUF\n SIZE 1 BY 2 ;\nEND BUF";
        let p = parse(def, lef).unwrap();
        assert_eq!(p.blocks[0].end, [1.25, 3.]);
        assert!(parse(def, "").is_err());
        assert!(parse(&def.replace("500 2000", "500 4000"), lef).is_err());
    }
}
