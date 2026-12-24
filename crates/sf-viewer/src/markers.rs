//! Calibre ASCII results with polygons and edges in the primary cell frame.
//! Keep integer RDB coordinates. The viewport applies the RDB/DBU ratio only
//! when focusing and painting a marker. Rule descriptions stay out of memory.
use std::collections::{BTreeMap, BTreeSet};

/// Only used by the local locator. Counts come from the complete, bound
/// summary, never from the size of a marker prefix.
#[derive(Debug)]
pub struct Sample {
    pub source_count: u64,
    pub sample_count: u64,
    pub per_rule: u64,
    pub rule_counts: BTreeMap<String, u64>,
}

#[derive(Debug)]
pub struct Markers {
    pub rules: Vec<Rule>,
    /// Database units per micrometre in this results file.
    pub units: f64,
    pub sample: Option<Sample>,
}

#[derive(Debug)]
pub struct Rule {
    pub name: String,
    /// Source order. The marker number in the RDB is the index plus one.
    pub shapes: Vec<Shape>,
}

#[derive(Debug)]
pub enum Shape {
    Polygon(Vec<[i64; 2]>),
    Edges(Vec<[i64; 4]>),
}

// Input bytes are separately bounded by the verified report reader. Bound
// decoded storage as well: short coordinate tokens can expand considerably.
const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_RULES: usize = 65_536;
const MAX_MARKERS: usize = 1_500_000;
const MAX_PAIRS: usize = 8_000_000;
const MAX_ROWS_PER_SHAPE: usize = 65_536;
const MAX_EXACT: u64 = (1 << 53) - 1;

type Parsed<T> = Result<T, &'static str>;
type Lines<'a> = std::str::Lines<'a>;

fn next<'a>(lines: &mut Lines<'a>) -> Parsed<&'a str> {
    lines.next().ok_or("Truncated marker database.")
}

fn number(field: Option<&str>) -> Parsed<usize> {
    field
        .filter(|s| s.as_bytes()[0].is_ascii_digit())
        .and_then(|s| s.parse().ok())
        .ok_or("Invalid marker count, sequence number or unit scale.")
}

fn coordinates<const N: usize>(
    lines: &mut Lines<'_>,
    rows: usize,
    remaining: &mut usize,
) -> Parsed<Vec<[i64; N]>> {
    if !(1..=MAX_ROWS_PER_SHAPE).contains(&rows) {
        return Err("Invalid or oversized marker.");
    }
    *remaining = remaining
        .checked_sub(rows * (N / 2))
        .ok_or("Too many marker coordinates.")?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(rows)
        .map_err(|_| "Insufficient memory for marker coordinates.")?;
    for _ in 0..rows {
        let mut fields = next(lines)?.split_ascii_whitespace();
        let mut row = [0; N];
        for coord in &mut row {
            let token = fields.next().ok_or("Incomplete marker coordinate.")?;
            if token == "CN" {
                return Err("Cell transforms in marker data are not supported.");
            }
            let value: i64 = token.parse().map_err(|_| "Invalid marker coordinate.")?;
            if value.unsigned_abs() > MAX_EXACT || token.starts_with('+') {
                return Err("Unsupported marker coordinate.");
            }
            *coord = value;
        }
        if fields.next().is_some() {
            return Err("Unexpected marker data after coordinates.");
        }
        output.push(row);
    }
    Ok(output)
}

/// Call with the top and hierarchical result count from the matching DRC
/// summary. Reject partial databases rather than navigating a misleading subset.
pub fn parse(bytes: &[u8], expected_top: &str, expected_count: u64) -> Result<Markers, String> {
    if bytes.len() > MAX_BYTES || expected_count > MAX_MARKERS as u64 {
        return Err("Marker database exceeds the viewer limit.".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "Unsupported marker database encoding.")?;
    if text.contains('\0') {
        return Err("Binary results are not supported.".into());
    }
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    let mut header = next(&mut lines)?.split_ascii_whitespace();
    if header.next() != Some(expected_top) {
        return Err("Marker database top does not match the DRC report.".into());
    }
    let units = number(header.next())?;
    if units == 0 || units as u64 > MAX_EXACT || header.next().is_some() {
        return Err("Invalid marker database scale or header.".into());
    }
    let mut rules = Vec::new();
    let mut names = BTreeSet::new();
    let mut left = expected_count as usize;
    let mut pairs = MAX_PAIRS;
    while let Some(line) = lines.next() {
        let name = line.trim_ascii();
        if name.is_empty() {
            continue;
        }
        if name.len() > 512
            || !name.bytes().all(|b| b.is_ascii_graphic())
            || names.len() >= MAX_RULES
            || !names.insert(name)
        {
            return Err("Invalid, duplicate or excessive marker rule names.".into());
        }
        // Calibre may append a timestamp to this line.
        let mut fields = next(&mut lines)?.split_ascii_whitespace();
        let stored = number(fields.next())?;
        let total = number(fields.next())?;
        let descriptions = number(fields.next())?;
        if stored != total || descriptions > 65_536 {
            return Err("Incomplete marker set or oversized rule metadata.".into());
        }
        left = left
            .checked_sub(stored)
            .ok_or("Marker count exceeds the DRC summary.")?;
        for _ in 0..descriptions {
            next(&mut lines)?;
        }
        if stored == 0 {
            continue;
        }
        let mut shapes = Vec::new();
        shapes
            .try_reserve_exact(stored)
            .map_err(|_| "Insufficient memory for markers.")?;
        for id in 1..=stored {
            let mut fields = next(&mut lines)?.split_ascii_whitespace();
            let kind = fields.next();
            if number(fields.next())? != id {
                return Err("Marker sequence is incomplete or out of order.".into());
            }
            let rows = number(fields.next())?;
            if fields.next().is_some() {
                return Err("Unsupported marker record header.".into());
            }
            shapes.push(match kind {
                Some("p") if rows >= 3 => {
                    Shape::Polygon(coordinates(&mut lines, rows, &mut pairs)?)
                }
                Some("e") => Shape::Edges(coordinates(&mut lines, rows, &mut pairs)?),
                _ => return Err("Invalid polygon or unsupported marker type.".into()),
            });
        }
        rules.push(Rule {
            name: name.to_owned(),
            shapes,
        });
    }
    if left != 0 {
        return Err("Fewer markers than the DRC summary.".into());
    }
    Ok(Markers {
        units: units as f64,
        rules,
        sample: None,
    })
}

/// Each sampled block is itself complete, with ordinals starting at one.
/// Verify its length against the corresponding rule in the original summary.
pub fn parse_sample(bytes: &[u8], top: &str, sample: Sample) -> Result<Markers, String> {
    let total = sample
        .rule_counts
        .values()
        .try_fold(0u64, |sum, n| sum.checked_add(*n));
    if sample.per_rule == 0
        || sample.sample_count == 0
        || sample.sample_count > sample.source_count
        || total != Some(sample.source_count)
    {
        return Err("Invalid sample limits or source totals.".into());
    }
    let mut db = parse(bytes, top, sample.sample_count)?;
    if db.rules.len() != sample.rule_counts.len()
        || db.rules.iter().any(|r| {
            sample
                .rule_counts
                .get(&r.name)
                .is_none_or(|&count| count.min(sample.per_rule) != r.shapes.len() as u64)
        })
    {
        return Err("Sample does not match per-rule counts in the complete DRC report.".into());
    }
    db.sample = Some(sample);
    Ok(db)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "TOP 10000\n\nZERO\n0 0 1\nmetadata\nWIDTH\n2 2 1 timestamp\nnote\np 1 3\n-5 0\n10 5\n10 0\ne 2 2\n0 1 2 3\n4 5 6 7\n";

    #[test]
    fn reads_shapes_and_scale_without_rounding() {
        for input in [SAMPLE.to_owned(), SAMPLE.replace('\n', "\r\n")] {
            let m = parse(input.as_bytes(), "TOP", 2).unwrap();
            assert_eq!(m.units, 10000.);
            assert_eq!(m.rules.len(), 1);
            assert_eq!(m.rules[0].name, "WIDTH");
            let [Shape::Polygon(points), Shape::Edges(edges)] = &m.rules[0].shapes[..] else {
                panic!("incorrect marker type or sequence")
            };
            assert_eq!(points, &[[-5, 0], [10, 5], [10, 0]]);
            assert_eq!(edges, &[[0, 1, 2, 3], [4, 5, 6, 7]]);
        }
        assert!(
            parse(b"TOP 1000\nZERO\n0 0 0\n", "TOP", 0)
                .unwrap()
                .rules
                .is_empty()
        );
    }

    #[test]
    fn sampled_prefixes_require_every_positive_rule_and_its_own_exact_quota() {
        let text = "TOP 1000\nB\n2 2 0\ne 1 1\n0 0 1 1\ne 2 1\n2 2 3 3\nA\n1 1 0\ne 1 1\n5 5 6 6\n";
        let sample = || Sample {
            source_count: 5_000_000_001,
            sample_count: 3,
            per_rule: 2,
            rule_counts: BTreeMap::from([("A".into(), 1), ("B".into(), 5_000_000_000)]),
        };
        let db = parse_sample(text.as_bytes(), "TOP", sample()).unwrap();
        assert_eq!(db.rules[0].name, "B");
        assert_eq!(db.rules[1].name, "A");
        assert_eq!(db.sample.unwrap().source_count, 5_000_000_001);
        for bad in [0, 1, 3] {
            let mut invalid = sample();
            invalid.per_rule = bad;
            assert!(parse_sample(text.as_bytes(), "TOP", invalid).is_err());
        }
        let mut invalid = sample();
        invalid.source_count = 27;
        assert!(parse_sample(text.as_bytes(), "TOP", invalid).is_err());
        let mut invalid = sample();
        invalid.rule_counts = BTreeMap::from([("B".into(), 1), ("A".into(), 5_000_000_000)]);
        assert!(parse_sample(text.as_bytes(), "TOP", invalid).is_err());
        for (from, to) in [
            ("A\n", "C\n"),
            ("2 2 0", "2 9 0"),
            ("e 2 1", "e 1 1"),
            ("TOP", "OTHER"),
        ] {
            assert!(parse_sample(text.replace(from, to).as_bytes(), "TOP", sample()).is_err());
        }
    }

    #[test]
    fn rejects_mismatches_and_unsupported_records() {
        assert!(parse(SAMPLE.as_bytes(), "OTHER", 2).is_err());
        assert!(parse(SAMPLE.as_bytes(), "TOP", 3).is_err());
        assert!(parse(SAMPLE.as_bytes(), "TOP", 1).is_err());
        for (from, to) in [
            ("TOP 10000", "TOP 0"),
            ("2 2 1 timestamp", "2 3 1"),
            ("-5 0", "CN CHILD c 1 0 0 1 0 0 0\n-5 0"),
            ("p 1 3", "p 1 2"),
            ("e 2 2", "e 3 2"),
            ("e 2 2", "x 2 2"),
            ("e 2 2", "e 2 0"),
            ("4 5 6 7", "4 5 6"),
            ("4 5 6 7", "4 5 6 7 8"),
            ("4 5 6 7", ""),
            ("4 5 6 7", "4 5 6 7\nWIDTH\n0 0 0"),
            ("p 1 3", "p 1 9999999999999999"),
            ("-5 0", "9007199254740992 0"),
            ("-5 0", "0\0 0"),
        ] {
            assert!(
                parse(SAMPLE.replace(from, to).as_bytes(), "TOP", 2).is_err(),
                "{to}"
            );
        }
        assert!(parse(b"TOP 1\nX\n0 0 3\n", "TOP", 0).is_err());
        assert!(parse(b"TOP 1\n", "TOP", u64::MAX).is_err());
    }

    #[test]
    #[ignore = "requires a local ASCII results database and verified top and count"]
    fn parse_local_results() {
        let file = std::env::var_os("SF_MARKER_RDB").unwrap();
        let top = std::env::var("SF_MARKER_TOP").unwrap();
        let count = std::env::var("SF_MARKER_COUNT").unwrap().parse().unwrap();
        let data = std::fs::read(file).unwrap();
        let t = std::time::Instant::now();
        let m = parse(&data, &top, count).unwrap();
        let mut p = 0u64;
        let mut e = 0u64;
        for shape in m.rules.iter().flat_map(|r| &r.shapes) {
            match shape {
                Shape::Polygon(_) => p += 1,
                Shape::Edges(_) => e += 1,
            }
        }
        assert_eq!(p + e, count);
        println!(
            "rules={} polygons={p} edges={e} units={} elapsed={:?}",
            m.rules.len(),
            m.units,
            t.elapsed()
        );
    }
}
