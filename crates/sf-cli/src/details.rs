use serde_json::{Value, json};
use sf_core::{Cell, CellId, Point, Transform};
use sf_gds::{Document, Element};

fn xy(p: Point) -> [i64; 2] {
    [p.x, p.y]
}

fn orientation(t: Option<Transform>) -> Value {
    let t = t.unwrap_or_default();
    json!({"reflected":t.reflected,"degrees":t.degrees(),"scale":t.scale()})
}

/// Opt-in local data only. Repeated cells and arrays stay hierarchical.
pub fn cell(doc: &Document, id: &CellId, c: &Cell) -> Value {
    let rectangles: Vec<_> = c
        .shapes
        .iter()
        .map(|s| {
            json!({
                "layer":[s.layer,s.datatype],"corners":[xy(s.rect.min),xy(s.rect.max)]
            })
        })
        .collect();
    let polygons:Vec<_> = c.polygons.iter().map(|s|json!({
        "layer":[s.layer,s.datatype],"vertices":s.vertices.iter().copied().map(xy).collect::<Vec<_>>()
    })).collect();
    let paths:Vec<_> = c.paths.iter().map(|s|json!({
        "layer":[s.layer,s.datatype],"points":s.points.iter().copied().map(xy).collect::<Vec<_>>(),
        "width":s.width, "path_type":s.path_type,"extensions":s.extensions
    })).collect();
    let texts: Vec<_> = c
        .texts
        .iter()
        .map(|s| {
            json!({
                "layer":[s.layer,s.text_type],"string":s.string,"origin":xy(s.origin),
                "width":s.width,"path_type":s.path_type,"presentation":s.presentation,
                "transform":orientation(s.transform)
            })
        })
        .collect();
    let instances: Vec<_> = c
        .instances
        .iter()
        .map(|i| {
            json!({
                "target":i.target.0,"origin":xy(i.origin),"transform":orientation(i.transform),
                "array":i.array.map(|a|json!({"columns":a.columns,"rows":a.rows,
                    "column_end":xy(a.column_end),"row_end":xy(a.row_end)}))
            })
        })
        .collect();
    let mut detail = json!({"rectangles":rectangles,"polygons":polygons,"paths":paths,"texts":texts,"instances":instances});
    for (field, element) in [
        ("rectangles", Element::Rectangle as fn(usize) -> Element),
        ("polygons", Element::Polygon),
        ("paths", Element::Path),
        ("texts", Element::Text),
        ("instances", Element::Instance),
    ] {
        for (index, object) in detail[field].as_array_mut().unwrap().iter_mut().enumerate() {
            object["properties"] = json!(doc.properties(id, element(index)));
        }
    }
    detail
}
