//! Compare sealed runs without accepting either pathname over MCP.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env,
    path::Path,
    process::{Command, Stdio},
};

pub fn compare(before: &Path, after: &Path) -> Result<Value, String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let name = "scripts/sf_signoff/compare.py";
    let mut script = exe.parent().ok_or("No program directory")?.join(name);
    if cfg!(debug_assertions) && !script.is_file() {
        script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(name);
    }
    if !script.is_file() || script.is_symlink() {
        return Err("Missing comparison worker.".into());
    }
    let mut cmd = Command::new(if cfg!(windows) { "python" } else { "python3" });
    cmd.args(["-I", "-B"])
        .arg(script)
        .arg("--")
        .arg(before)
        .arg(after)
        .stdin(Stdio::null());
    for (key, _) in env::vars_os() {
        if key
            .to_str()
            .is_some_and(|k| k.ends_with("_KEY") || k.ends_with("_TOKEN"))
        {
            cmd.env_remove(key);
        }
    }
    let out = cmd
        .output()
        .map_err(|_| "Python 3 required for comparing DRC evidence.")?;
    if !out.status.success() {
        let message: Value = serde_json::from_slice(&out.stderr).unwrap_or_default();
        return Err(message["message"]
            .as_str()
            .unwrap_or("Comparison failed. Check both run directories.")
            .to_string());
    }
    let report: Value =
        serde_json::from_slice(&out.stdout).map_err(|_| "Invalid DRC comparison.")?;
    if report["schema"] != "siliconforge.drc-comparison.v1"
        || report["release_allowed"] != false
        || !report["rules"].is_object()
    {
        return Err("Unrecognized DRC comparison.".into());
    }
    Ok(report)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    prefix: String,
}

pub fn page(report: &Value, args: Value) -> Result<Value, String> {
    let q: Query =
        serde_json::from_value(args).map_err(|_| "Expected an optional rule prefix and offset.")?;
    if q.prefix.len() > 256 {
        return Err("Rule prefix too long.".into());
    }
    let mut rows: Vec<_> = report["rules"]
        .as_object()
        .ok_or("Missing rule table.")?
        .iter()
        .filter(|(name, _)| name.starts_with(&q.prefix))
        .collect();
    rows.sort_by_key(|(name, row)| {
        let changes = match (row["removed"].as_u64(), row["added"].as_u64()) {
            (Some(r), Some(a)) => r.saturating_add(a),
            _ => row["delta"].as_i64().unwrap_or_default().unsigned_abs(),
        };
        (std::cmp::Reverse(changes), *name)
    });
    let n = rows.len();
    if q.offset > n {
        return Err("Offset outside rule list.".into());
    }
    let matches: Vec<_> = rows
        .into_iter()
        .skip(q.offset)
        .take(20)
        .map(|(name, row)| json!({"rule":name,"counts":row}))
        .collect();
    let end = q.offset + matches.len();
    Ok(
        json!({"before":report["before"],"after":report["after"],"totals":report["totals"],
        "marker_comparison":report["marker_comparison"],"filtered_count":n,"rules":matches,
        "next_offset":(end<n).then_some(end),"release_allowed":false}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pages_report_churn_even_when_net_is_unchanged() {
        let mut r = json!({"rules":{"A":{"delta":-1,"added":0,"removed":1},"B":{"delta":0,"added":2,"removed":2}}});
        for i in 1..22 {
            r["rules"][format!("C{i:02}")] = json!({"delta":0});
        }
        let p = page(&r, json!({})).unwrap();
        assert_eq!(p["rules"][0]["rule"], "B");
        assert_eq!(p["next_offset"], 20);
        assert_eq!(
            page(&r, json!({"offset":20,"prefix":"C"})).unwrap()["rules"][0]["rule"],
            "C21"
        );
        assert!(page(&r, json!({"file":"bad"})).is_err());
        assert!(page(&r, json!({"offset":24})).is_err());
    }
}
