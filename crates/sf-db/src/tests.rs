use crate::{Database, Result, write};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Barrier},
    thread,
    time::SystemTime,
};

struct Case(PathBuf);
impl Case {
    fn new() -> Self {
        let mut dir = std::env::temp_dir();
        dir.push(format!(
            "sf-db-{}-{}-{}",
            std::process::id(),
            thread::current().name().unwrap_or("test").replace(':', "_"),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        Database::create(&dir, asset).unwrap();
        Self(dir)
    }
    fn db(&self) -> Database {
        Database::open(&self.0).unwrap()
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn asset(dir: &Path) -> Result<Value> {
    write(&dir.join("asset.json"), b"{}")?;
    Ok(json!({"release_allowed":false}))
}
#[test]
fn only_one_concurrent_successor() {
    let c = Case::new();
    let gate = Arc::new(Barrier::new(2));
    let jobs: Vec<_> = ["place-a", "place-b"]
        .into_iter()
        .map(|name| {
            let db = c.db();
            let b = gate.clone();
            thread::spawn(move || {
                db.commit(&db.current().head, "place", name, |p| {
                    let v = asset(p)?;
                    b.wait();
                    Ok(v)
                })
            })
        })
        .collect();
    assert_eq!(
        jobs.into_iter()
            .map(|j| j.join().unwrap())
            .filter(Result::is_ok)
            .count(),
        1
    );
    assert_eq!(c.db().history().len(), 2);
}
#[test]
fn partial_output_never_advances_the_head() {
    let c = Case::new();
    let db = c.db();
    let h = &db.current().head;
    let failed = db.commit(h, "place", "a", |dir| {
        asset(dir)?;
        Err("interrupted".into())
    });
    assert!(failed.is_err());
    assert_eq!(&c.db().current().head, h);
    c.db().commit(h, "place", "b", asset).unwrap();
    assert!(db.commit(h, "place", "a", asset).is_err());
    assert_eq!(c.db().current().actor, "b");
}
#[test]
fn audit_detects_asset_changes_and_unexpected_files() {
    let c = Case::new();
    let db = c.db();
    db.commit(&db.current().head, "place", "builder", asset)
        .unwrap();
    fs::write(c.0.join("r1/extra.json"), b"{}").unwrap();
    assert!(Database::open(&c.0).is_err());
    fs::remove_file(c.0.join("r1/extra.json")).unwrap();
    fs::write(c.0.join("r0/asset.json"), b"[]").unwrap();
    assert!(Database::open(&c.0).is_err());
    assert!(db.json(0, "asset.json").is_err());
}
#[test]
fn changing_an_ancestor_breaks_the_chain() {
    let c = Case::new();
    let db = c.db();
    db.commit(&db.current().head, "route", "worker", asset)
        .unwrap();
    let file = c.0.join("r0/manifest.json");
    let m = fs::read_to_string(&file)
        .unwrap()
        .replace("operator", "other");
    fs::write(file, m).unwrap();
    assert!(Database::open(&c.0).is_err());
}
