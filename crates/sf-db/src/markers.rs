//! Cross-probe top-cell DRC markers against compiler objects, before any
//! external fill. Intersecting bounding boxes are navigation hints only.
use crate::Result;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

type Rect = [i64; 4];
const MAX_CANDIDATES: usize = 64;
const LINK_BUDGET: usize = 250_000;

#[derive(Deserialize)]
struct Marker<'a> {
    rule: &'a str,
    kind: &'a str,
    count: u64,
    bbox_dbu: Option<Rect>,
}

fn convert(raw: Rect, dbu: i64, units: i64) -> Result<Rect> {
    if units <= 0 || dbu <= 0 || raw[0] > raw[2] || raw[1] > raw[3] {
        return Err("Invalid marker scale or bounds".into());
    }
    let mut result = [0; 4];
    for (i, v) in raw.into_iter().enumerate() {
        let scaled = i128::from(v) * i128::from(dbu);
        let base = i128::from(units);
        let n = if i < 2 {
            scaled.div_euclid(base)
        } else {
            -(-scaled).div_euclid(base)
        };
        result[i] = i64::try_from(n).map_err(|_| "Marker coordinate overflow")?;
    }
    Ok(result)
}

fn intersects(a: Rect, b: Rect) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

// Median bounding-volume hierarchy. Fully contained subtrees contribute
// exact counts without enumerating every object in a density window.
type Candidate<'a> = (&'a String, Rect);
struct Spatial {
    bounds: Rect,
    children: Option<Box<[Spatial; 2]>>,
}
impl Spatial {
    fn build(rows: &mut [Candidate<'_>]) -> Self {
        let mut bounds = rows[0].1;
        for (_, b) in rows.iter() {
            for j in 0..2 {
                bounds[j] = bounds[j].min(b[j]);
                bounds[j + 2] = bounds[j + 2].max(b[j + 2]);
            }
        }
        let children = if rows.len() > 32 {
            let axis = usize::from(bounds[1].abs_diff(bounds[3]) > bounds[0].abs_diff(bounds[2]));
            let n = rows.len() / 2;
            rows.select_nth_unstable_by_key(n, |(name, b)| {
                (i64::midpoint(b[axis], b[axis + 2]), *name)
            });
            let (a, b) = rows.split_at_mut(n);
            Some(Box::new([Self::build(a), Self::build(b)]))
        } else {
            None
        };
        Self { bounds, children }
    }
    fn visit<'a>(
        &self,
        rows: &[Candidate<'a>],
        q: Rect,
        out: &mut Vec<&'a String>,
        budget: &mut usize,
    ) -> Result<usize> {
        *budget = budget
            .checked_sub(1)
            .ok_or("DRC spatial search budget exhausted")?;
        let b = self.bounds;
        if !intersects(q, b) {
            return Ok(0);
        }
        if q[0] <= b[0] && q[1] <= b[1] && q[2] >= b[2] && q[3] >= b[3] {
            out.extend(rows.iter().take(MAX_CANDIDATES - out.len()).map(|x| x.0));
            return Ok(rows.len());
        }
        if let Some(pair) = &self.children {
            let (l, r) = rows.split_at(rows.len() / 2);
            return Ok(pair[0].visit(l, q, out, budget)? + pair[1].visit(r, q, out, budget)?);
        }
        let mut count = 0;
        for &(id, b) in rows {
            if intersects(q, b) {
                count += 1;
                if out.len() < MAX_CANDIDATES {
                    out.push(id)
                }
            }
        }
        Ok(count)
    }
}

/// Attach one node per parser record. One unlocated record can stand for
/// many results. Rule counts always include those results. No partial commit.
pub fn attach(index: &mut Value, drc: &Value, parsed: &Value) -> Result<()> {
    let evidence = &parsed["evidence"];
    let count = drc["count"].as_u64().ok_or("Missing DRC total")?;
    let dbu = index["dbu_per_micron"]
        .as_i64()
        .ok_or("Missing design DBU")?;
    let units = evidence["rdb_units_per_um"].as_i64().unwrap_or(0);
    let nodes = index["objects"]
        .as_object()
        .ok_or("Missing design objects")?;
    let records = parsed["violations"]
        .as_array()
        .ok_or("Missing DRC records")?;
    let rules = drc["rules"].as_object().ok_or("Missing DRC rules")?;
    if index["schema"] != "siliconforge.objects.v1"
        || index["stage"] != "stream"
        || index["total_objects"] != nodes.len()
        || !index["counts"].is_object()
        || !index["counts"]["violation"].is_null()
        || !index["counts"]["rule"].is_null()
        || dbu <= 0
        || evidence["format"] != "calibre.drc"
        || evidence["primary"] != index["top"]
        || !index["top"].is_string()
        || drc["status"] != if count == 0 { "PASS" } else { "FAIL" }
        || ["status", "count", "evidence"]
            .iter()
            .any(|&k| drc[k] != parsed[k])
        || (!evidence["rdb_units_per_um"].is_null() && units <= 0)
        || records.len() > 25_000
        || rules.len() > 65536
    {
        return Err("Invalid or conflicting DRC evidence".into());
    }
    let mut candidates = Vec::new();
    for (id, node) in nodes {
        if matches!(node["kind"].as_str(), Some("inst" | "wire" | "via")) {
            let bbox = Rect::deserialize(&node["bbox"]).map_err(|_| "Invalid candidate box")?;
            candidates.push((id, bbox));
        }
    }
    let spatial =
        (!candidates.is_empty() && !records.is_empty()).then(|| Spatial::build(&mut candidates));
    let mut budget = 50_000_000;
    let mut additions = BTreeMap::new();
    let mut remaining = BTreeMap::new();
    let mut sum = 0u64;
    for (name, n) in rules {
        let n = n.as_u64().ok_or("Invalid rule count")?;
        sum = sum.checked_add(n).ok_or("Rule count overflow")?;
        if n > 0 {
            if name.is_empty() || name.len() > 256 || !name.bytes().all(|c| c.is_ascii_graphic()) {
                return Err("Invalid rule name".into());
            }
            remaining.insert(name.as_str(), n);
            additions.insert(
                format!("rule:{name}"),
                json!({"kind":"rule","name":name,"count":n,"links":[]}),
            );
        }
    }
    if sum != count || nodes.len() + additions.len() + records.len() > crate::objects::OBJECT_BUDGET
    {
        return Err("Invalid rule total or too many objects".into());
    }
    let rule_count = additions.len();
    let mut located = 0u64;
    // Reserve one rule link per record. Density windows can cover most of
    // the block. Bound only the overlap sample, never the spatial count,
    // rule links, coordinates or the number of accepted DRC records.
    let sample_limit = (LINK_BUDGET / records.len().max(1))
        .saturating_sub(1)
        .min(MAX_CANDIDATES);
    for (i, v) in records.iter().enumerate() {
        let m = Marker::deserialize(v).map_err(|_| "Malformed DRC record")?;
        let rem = remaining.get_mut(m.rule).ok_or("Unexpected rule")?;
        if m.count == 0 || m.count > *rem {
            return Err("Mismatched marker count".into());
        }
        *rem -= m.count;
        let name = (i + 1).to_string();
        let id = format!("violation:{name}");
        let rule = format!("rule:{}", m.rule);
        additions
            .get_mut(&rule)
            .and_then(|r| r["links"].as_array_mut())
            .ok_or("Invalid rule links")?
            .push(json!(id));
        let mut node = json!({"kind":"violation","name":name,"rule":m.rule,"count":m.count,"marker_kind":m.kind});
        let mut links = vec![Value::String(rule)];
        let mut hits = 0usize;
        match (m.kind, m.bbox_dbu) {
            ("unlocated", None) => {}
            ("edge" | "polygon", Some(raw)) if m.count == 1 => {
                let bbox = convert(raw, dbu, units)?;
                node["bbox"] = json!(bbox);
                node["bbox_rdb"] = json!(raw);
                node["rdb_units_per_um"] = json!(units);
                located += 1;
                if let Some(spatial) = &spatial {
                    let mut sample = Vec::new();
                    hits = spatial.visit(&candidates, bbox, &mut sample, &mut budget)?;
                    sample.truncate(sample_limit);
                    sample.sort_unstable();
                    links.extend(sample.into_iter().map(|name| json!(name)));
                }
            }
            _ => return Err("Invalid marker geometry".into()),
        }
        node["candidate_count"] = json!(hits);
        node["candidate_links_truncated"] = json!(hits > sample_limit);
        node["candidate_basis"] = json!("compiler_bbox_overlap_only");
        node["links"] = Value::Array(links);
        additions.insert(id, node);
    }
    if remaining.values().any(|&v| v != 0)
        || evidence["located_count"] != located
        || evidence["unlocated_count"] != count - located
        || additions.keys().any(|k| nodes.contains_key(k))
    {
        return Err("DRC rule or location counts disagree".into());
    }
    let total = nodes.len() + additions.len();
    index["objects"]
        .as_object_mut()
        .ok_or("Missing index")?
        .extend(additions);
    index["counts"]["violation"] = json!(records.len());
    index["counts"]["rule"] = json!(rule_count);
    index["total_objects"] = json!(total);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::objects::query;

    #[test]
    fn dense_windows_have_exact_counts_and_bounded_links() {
        let ids: Vec<_> = (0..10000).map(|i| i.to_string()).collect();
        let mut rows: Vec<_> = ids
            .iter()
            .zip(0_i64..)
            .map(|(id, n)| (id, [n % 100, n / 100, n % 100 + 1, n / 100 + 1]))
            .collect();
        let tree = Spatial::build(&mut rows);
        for q in [
            [0, 0, 100, 100],
            [1, 5, 2, 6],
            [-10, 20, 5, 70],
            [200, 200, 300, 300],
        ] {
            let mut links = vec![];
            let n = tree.visit(&rows, q, &mut links, &mut 10000).unwrap();
            assert_eq!(n, rows.iter().filter(|r| intersects(q, r.1)).count());
            assert_eq!(links.len(), n.min(MAX_CANDIDATES));
        }
        assert!(tree.visit(&rows, [0; 4], &mut vec![], &mut 0).is_err());
    }
    fn fixture() -> (Value, Value, Value) {
        let index = json!({
            "schema":"siliconforge.objects.v1","top":"sample","stage":"stream","dbu_per_micron":1000,
            "total_objects":2,"counts":{"inst":1,"wire":1},"objects":{
               "inst:A":{"kind":"inst","name":"A","bbox":[-3,-2,5,10],"links":[]},
               "wire:B":{"kind":"wire","name":"B","bbox":[40,30,50,60],"links":[]}
            }
        });
        let drc = json!({"count":3,"status":"FAIL","rules":{"X":3,"Y":0},
            "evidence":{"primary":"sample","format":"calibre.drc","located_count":1,
                         "unlocated_count":2,"rdb_units_per_um":10000}});
        let parsed = json!({"count":3,"status":"FAIL","evidence":drc["evidence"],
            "violations":[{"rule":"X","kind":"edge","bbox_dbu":[-31,-3,-7,10],"count":1},
                          {"rule":"X","kind":"unlocated","bbox_dbu":null,"count":2}]});
        (index, drc, parsed)
    }
    #[test]
    fn outward_rounding_and_unlocated_aggregates() {
        let (mut index, drc, parsed) = fixture();
        attach(&mut index, &drc, &parsed).unwrap();
        let v = query(&index, "violation:1").unwrap();
        assert_eq!(v["bbox"], json!([-4, -1, 0, 1]));
        assert_eq!(v["bbox_rdb"], json!([-31, -3, -7, 10]));
        assert_eq!(v["links"], json!(["rule:X", "inst:A"]));
        let other = query(&index, "violation:2").unwrap();
        assert!(other.get("bbox").is_none());
        assert_eq!(other["links"], json!(["rule:X"]));
        assert_eq!(query(&index, "rule:X").unwrap()["count"], 3);
        assert!(query(&index, "rule:Y").is_err());
        assert_eq!(index["total_objects"], 5);
        assert!(attach(&mut index, &drc, &parsed).is_err());
    }
    #[test]
    fn dense_windows_keep_every_marker_and_each_exact_hit_count() {
        let (mut index, mut drc, mut parsed) = fixture();
        let n = 6_052usize;
        let objects = index["objects"].as_object_mut().unwrap();
        for i in 0..70 {
            objects.insert(
                format!("inst:G{i}"),
                json!({"kind":"inst","name":format!("G{i}"),"bbox":[0,0,4,4],"links":[]}),
            );
        }
        index["total_objects"] = json!(72);
        index["counts"]["inst"] = json!(71);
        drc["count"] = json!(n);
        drc["rules"]["X"] = json!(n);
        drc["evidence"]["located_count"] = json!(n);
        drc["evidence"]["unlocated_count"] = json!(0);
        parsed["count"] = json!(n);
        parsed["evidence"] = drc["evidence"].clone();
        let marker =
            json!({"rule":"X","kind":"polygon","bbox_dbu":[-1000,-1000,1000,1000],"count":1});
        parsed["violations"] = Value::Array(vec![marker; n]);
        attach(&mut index, &drc, &parsed).unwrap();
        let nodes = &index["objects"];
        assert_eq!(nodes["rule:X"]["links"].as_array().unwrap().len(), n);
        for i in 1..=n {
            let m = &nodes[format!("violation:{i}")];
            assert_eq!(m["candidate_count"], 72);
            assert_eq!(m["candidate_links_truncated"], true);
            assert_eq!(m["links"][0], "rule:X");
            assert_eq!(m["links"].as_array().unwrap().len(), LINK_BUDGET / n);
            assert_eq!(m["bbox"], json!([-100, -100, 100, 100]));
        }
    }
    #[test]
    fn inconsistent_import_is_atomic() {
        let (mut index, drc, parsed) = fixture();
        let original = index.clone();
        for (path, bad) in [
            ("/evidence/rdb_units_per_um", json!(2000)),
            ("/violations/0/bbox_dbu", json!([0, 1, -2, 0])),
            ("/violations/1/count", json!(1)),
            ("/violations/1/rule", json!("Y")),
            ("/violations/1/bbox_dbu", json!([0, 0, 1, 1])),
        ] {
            let mut p = parsed.clone();
            *p.pointer_mut(path).unwrap() = bad;
            assert!(attach(&mut index, &drc, &p).is_err());
            assert_eq!(index, original);
        }
        assert!(convert([0, 0, i64::MAX, 0], 1000, 1).is_err());
    }
}
