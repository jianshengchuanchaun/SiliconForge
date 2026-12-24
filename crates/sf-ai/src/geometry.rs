//! On-demand evidence from a layout snapshot, independent of model replies.
use serde_json::{Value, json};
use sf_core::{CellId, Summary};
use sf_gds::Document;

/// Recompute the hierarchy. Neither cached prompt data nor a model can supply facts here.
/// Only bounded, per-cell evidence is returned. No geometry lists or labels are included.
pub fn verify_cell(doc: &Document, cell: &CellId) -> Result<Value, String> {
    let layout = doc.layout();
    let local = layout.cells.get(cell).ok_or("Unknown cell")?;
    let summaries = layout
        .inspect()
        .map_err(|e| format!("Geometry verification failed: {e}"))?;
    let summary = summaries.get(cell).ok_or("Missing cell summary")?;
    evidence(cell, local.shapes.len(), summary, doc.dbu_m())
}

fn evidence(
    cell: &CellId,
    local_rectangles: usize,
    s: &Summary,
    dbu_m: f64,
) -> Result<Value, String> {
    let dbu_um = dbu_m * 1e6;
    if !dbu_um.is_finite() || dbu_um <= 0.0 {
        return Err("Invalid database unit".into());
    }

    // Keep estimated bounds for diagnosis, never for adjudicating exact dimensions.
    // abs_diff covers the entire i64 span, including intervals crossing zero.
    let (bbox_status, width, height) = match s.bbox {
        None => ("empty", None, None),
        Some(_) if s.bbox_estimated => ("estimated", None, None),
        Some(b) => {
            if b.max.x < b.min.x || b.max.y < b.min.y {
                return Err("Inverted cell bounds".into());
            }
            (
                "exact",
                Some(b.max.x.abs_diff(b.min.x)),
                Some(b.max.y.abs_diff(b.min.y)),
            )
        }
    };
    let width_um = width.map(|w| w as f64 * dbu_um);
    let height_um = height.map(|h| h as f64 * dbu_um);
    let bbox_area_um2 = width_um.zip(height_um).map(|(w, h)| w * h);
    if [width_um, height_um, bbox_area_um2]
        .into_iter()
        .flatten()
        .any(|x| !x.is_finite())
        || (bbox_area_um2 == Some(0.0) && width != Some(0) && height != Some(0))
    {
        return Err("Cell dimensions outside numeric range".into());
    }

    Ok(json!({
        "schema": "siliconforge.geometry.v1",
        "source": "sf-core::Layout::inspect",
        "cell": cell.0,
        "top": s.top,
        "dbu_m": dbu_m,
        "dbu_um": dbu_um,
        "bbox_status": bbox_status,
        "bbox_estimated": s.bbox_estimated,
        "bbox_dbu": s.bbox.map(|b| [b.min.x, b.min.y, b.max.x, b.max.y]),
        "width_dbu": width,
        "height_dbu": height,
        "width_um": width_um,
        "height_um": height_um,
        "bbox_area_um2": bbox_area_um2,
        "coverage_area_um2": null,
        "local_rectangles": local_rectangles,
        "rectangle_occurrences": s.occurrences,
        "polygon_occurrences": s.polygon_occurrences,
        "path_occurrences": s.path_occurrences,
        "text_occurrences": s.text_occurrences,
        "electrical_semantics": "Unknown",
        "drc": "NOT_RUN",
        "lvs": "NOT_RUN",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sf_core::{Point, Rect};
    use sf_gds::{Editor, decode};

    #[test]
    fn array_core_uses_both_edges_and_distinguishes_hierarchy() {
        let doc = decode(include_bytes!("../../../examples/array-core.gds")).unwrap();
        let facts = verify_cell(&doc, &CellId("ARRAY_CORE".into())).unwrap();
        assert_eq!(facts["bbox_status"], "exact");
        assert_eq!(facts["bbox_dbu"], json!([-800, 0, 14000, 9600]));
        assert_eq!(facts["width_dbu"], 14800);
        assert_eq!(facts["height_dbu"], 9600);
        assert_eq!(facts["width_um"], 14.8);
        assert_eq!(facts["height_um"], 9.6);
        assert_eq!(facts["bbox_area_um2"], 142.08);
        assert!(facts["coverage_area_um2"].is_null());
        assert_eq!(facts["local_rectangles"], 20);
        assert_eq!(facts["rectangle_occurrences"], 807);
        assert_eq!(facts["path_occurrences"], 17);
        assert_eq!(facts["text_occurrences"], 6);
        assert_eq!(facts["drc"], "NOT_RUN");
        assert_eq!(facts["lvs"], "NOT_RUN");
    }

    #[test]
    fn estimated_bounds_do_not_settle_precise_measurements() {
        let doc = decode(include_bytes!("../../../examples/angles.gds")).unwrap();
        let facts = verify_cell(&doc, &CellId("ANGLES".into())).unwrap();
        assert_eq!(facts["bbox_status"], "estimated");
        assert_eq!(facts["bbox_estimated"], true);
        assert!(facts["bbox_dbu"].is_array());
        assert!(facts["width_um"].is_null());
        assert!(facts["height_dbu"].is_null());
        assert!(facts["bbox_area_um2"].is_null());
        assert_eq!(facts["polygon_occurrences"], 8);
    }

    #[test]
    fn empty_and_missing_cells_are_distinct() {
        let editor = Editor::blank();
        let facts = verify_cell(editor.document(), &CellId("TOP".into())).unwrap();
        assert_eq!(facts["bbox_status"], "empty");
        assert!(facts["bbox_dbu"].is_null());
        assert!(facts["width_um"].is_null());
        assert!(facts["bbox_area_um2"].is_null());
        assert_eq!(facts["rectangle_occurrences"], 0);
        assert!(verify_cell(editor.document(), &CellId("MISSING".into())).is_err());
    }

    #[test]
    fn full_signed_span_and_invalid_scales() {
        let id = CellId("SPAN".into());
        let s = Summary {
            bbox: Some(Rect {
                min: Point { x: i64::MIN, y: -1 },
                max: Point { x: i64::MAX, y: 1 },
            }),
            ..Summary::default()
        };
        let facts = evidence(&id, 0, &s, 1e-9).unwrap();
        assert_eq!(facts["width_dbu"], u64::MAX);
        assert_eq!(facts["height_dbu"], 2);
        for unit in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e200, 1e-250] {
            assert!(evidence(&id, 0, &s, unit).is_err());
        }
    }
}
