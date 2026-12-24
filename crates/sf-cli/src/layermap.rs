//! Local coverage of GDSII layer/type pairs in four-column Stream maps.
//! The map and its names never enter model context or the returned report.

use super::Failure;
use serde_json::{Value, json};
use sf_gds::Document;
pub(super) use sf_gds::layer_map::used_pairs;
use std::{fs, io::Read, path::Path};

pub(super) fn check(doc: &Document, path: &Path) -> Result<Value, Failure> {
    let f = fs::File::open(path).map_err(|_| ("LayerMap", "Cannot open layer map".to_owned()))?;
    check_reader(doc, f)
}

pub(super) fn check_reader(doc: &Document, reader: impl Read) -> Result<Value, Failure> {
    const LIMIT: u64 = 16 * 1024 * 1024;
    let mut text = String::new();
    reader
        .take(LIMIT + 1)
        .read_to_string(&mut text)
        .map_err(|_| ("LayerMap", "Cannot read UTF-8 layer map".to_owned()))?;
    if text.len() as u64 > LIMIT {
        return Err(("LayerMap", "Layer map exceeds 16 MiB".into()));
    }
    coverage(doc, &text).map_err(|e| ("LayerMap", e))
}

fn coverage(doc: &Document, text: &str) -> Result<Value, String> {
    let map = sf_gds::layer_map::StreamMap::parse(text)?;
    let sf_gds::layer_map::Coverage {
        used,
        missing,
        ambiguous,
    } = map.coverage(doc);
    Ok(json!({
        "schema": "siliconforge.layer-coverage.v1",
        "scope": "numeric_pairs_only",
        "map_rows": map.rows,
        "map_unique_pairs": map.unique_pairs(),
        "used_pairs": used,
        "covered_pairs": used - missing.len(),
        "ambiguous_pairs": ambiguous,
        "missing_count": missing.len(),
        "missing_pairs": missing,
        "process_compatibility": "UNKNOWN",
        "verification": {"drc": "NOT_RUN", "lvs": "NOT_RUN"}
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Document {
        sf_gds::decode(include_bytes!("../../../examples/tagged.gds")).unwrap()
    }

    #[test]
    fn counts_unique_pairs_from_child_cells_and_distinguishes_texttype() {
        let text = "\u{feff}# Test map\r\n; blank below\n\n\
                    TEST_SHAPE drawing 31 0 # rect and polygon\n\
                    TEST_TRACE\tdrawing\t32\t1\n\
                    TEST_LABEL text 33 0 // different texttype";
        let r = coverage(&sample(), text).unwrap();
        assert_eq!(r["used_pairs"], 3);
        assert_eq!(r["covered_pairs"], 2);
        assert_eq!(r["missing_count"], 1);
        assert_eq!(r["missing_pairs"], json!([[33, 2]]));
        assert!(!r.to_string().contains("TEST_"));
    }

    #[test]
    fn ambiguity_only_counts_used_pairs_with_distinct_bindings() {
        let text = "SHAPE drawing 31 0\nSHAPE drawing 31 0\n\
                    TRACE drawing 32 1\nTRACE pin 32 1\nLABEL text 33 2\n\
                    UNUSED drawing 99 0\nMORE drawing 99 0";
        let r = coverage(&sample(), text).unwrap();
        assert_eq!(r["map_rows"], 7);
        assert_eq!(r["map_unique_pairs"], 4);
        assert_eq!(r["covered_pairs"], 3);
        assert_eq!(r["ambiguous_pairs"], 1);
        assert_eq!(r["missing_pairs"], json!([]));
        assert_eq!(r["process_compatibility"], "UNKNOWN");
        assert_eq!(r["verification"], json!({"drc":"NOT_RUN","lvs":"NOT_RUN"}));
    }

    #[test]
    fn rejects_empty_or_malformed_maps_without_echoing_private_text() {
        let doc = sample();
        assert!(coverage(&doc, "# No data\n").is_err());
        for tail in ["31", "31 0 extra", "1:2 0", "-1 0", "1 *", "1 65536"] {
            let text = format!("A draw 31 0\nPRIVATE_NAME drawing {tail}");
            let msg = coverage(&doc, &text).unwrap_err();
            assert!(!msg.contains("PRIVATE_NAME"));
            assert!(msg.contains("line 2"));
        }
    }
}
