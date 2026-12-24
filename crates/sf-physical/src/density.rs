//! Finite arrays of process-qualified dummy tiles or via cuts. All coordinates
//! are integer DBU. Callers supply already clear windows and inflated keep-outs.
//! Foundry density measurement remains external to this generator.
use super::{Bbox, Layer, Result};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pattern {
    layer: Layer,
    /// A companion datatype for this layer's fill region, when required by the process.
    cover_datatype: Option<u16>,
    window: Bbox,
    tile: [i64; 2],
    pitch: [i64; 2],
    grid: i64,
    #[serde(default)]
    keepouts: Vec<Bbox>,
    #[serde(default)]
    min_tiles: usize,
}

fn valid([l, b, r, t]: Bbox, grid: i64) -> bool {
    l < r
        && b < t
        && [l, b, r, t]
            .into_iter()
            .all(|n| i32::try_from(n).is_ok() && n % grid == 0)
}

pub(super) fn expand(plan: &mut Value) -> Result<()> {
    let obj = plan.as_object_mut().ok_or("Expected an object")?;
    let mut budget = 100_000;
    let mut work = 2_000_000;
    for name in ["via_arrays", "density"] {
        let Some(data) = obj.remove(name) else {
            continue;
        };
        let patterns: Vec<Pattern> =
            serde_json::from_value(data).map_err(|e| format!("Invalid {name} pattern: {e}"))?;
        if patterns.is_empty() || patterns.len() > 256 {
            return Err("Expected 1 to 256 patterns".into());
        }
        let boxes = obj
            .entry("boxes")
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or("Expected boxes array")?;
        for p in patterns {
            let [w, h] = p.tile;
            let [dx, dy] = p.pitch;
            let [l, b, r, t] = p.window;
            if p.grid <= 0
                || !valid(p.window, p.grid)
                || p.keepouts.iter().any(|&v| !valid(v, p.grid))
                || w > dx
                || h > dy
                || [w, h, dx, dy]
                    .iter()
                    .any(|v| *v <= 0 || *v > i32::MAX as i64 || *v % p.grid != 0)
                || r - l < w
                || t - b < h
            {
                return Err(format!("Invalid {name} geometry or manufacturing grid"));
            }
            let n = (1 + (r - l - w) / dx)
                .checked_mul(1 + (t - b - h) / dy)
                .ok_or("Array count overflow")?;
            if n > budget || n * (1 + p.keepouts.len() as i64) > work {
                return Err("Tile or keep-out budget exceeded".into());
            }
            budget -= n;
            work -= n * (1 + p.keepouts.len() as i64);
            if let Some(dt) = p.cover_datatype {
                if name != "density" || dt == p.layer[1] || !p.keepouts.is_empty() {
                    return Err(
                        "Region cover requires a clear density window and a distinct datatype"
                            .into(),
                    );
                }
                boxes.push(json!({"layer":[p.layer[0],dt],"rect":p.window}));
            }
            let start = boxes.len();
            for y in (b..=t - h).step_by(dy as usize) {
                for x in (l..=r - w).step_by(dx as usize) {
                    if p.keepouts
                        .iter()
                        .any(|&[a, c, u, v]| x < u && x + w > a && y < v && y + h > c)
                    {
                        continue;
                    }
                    boxes.push(json!({"layer":p.layer,"rect":[x,y,x+w,y+h]}));
                }
            }
            if boxes.len() - start < p.min_tiles.max(1) {
                return Err(format!("Insufficient free sites for {name}"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn example() -> Value {
        json!({"density":[{"layer":[1,2],"window":[-100,0,300,200],"tile":[50,50],"pitch":[100,100],"grid":5,"keepouts":[[-100,0,50,50]]}]})
    }
    #[test]
    fn finite_grid() {
        let mut v = example();
        expand(&mut v).unwrap();
        assert_eq!(v["boxes"].as_array().unwrap().len(), 6);
        assert_eq!(v["boxes"][0]["rect"], json!([100, 0, 150, 50]));
        assert!(v.get("density").is_none());
    }
    #[test]
    fn rejects_invalid_or_excessive_fill() {
        for (k, x) in [
            ("grid", json!(0)),
            ("tile", json!([51, 50])),
            ("pitch", json!([40, 50])),
            ("window", json!([0, 0, 2000000, 2000000])),
            ("min_tiles", json!(7)),
        ] {
            let mut v = example();
            v["density"][0][k] = x;
            assert!(expand(&mut v).is_err())
        }
    }
}
