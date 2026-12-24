mod synthetic;
fn main() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let root = args
        .next()
        .map(std::path::PathBuf::from)
        .ok_or("Choose a new demo directory")?;
    let contacts = match args.next() {
        None => false,
        Some(flag) if flag == "--contacts" && args.next().is_none() => true,
        _ => return Err("Expected NEW_DIR [--contacts]".into()),
    };
    std::fs::create_dir(&root).map_err(|e| e.to_string())?;
    let db = root.join("db");
    let profile = root.join("model.json");
    let m = synthetic::make(&db)?;
    let m = if contacts { synthetic::contacted(m) } else { m };
    sf_db::write_json(&profile, &m)?;
    let result = sf_power::analyze(&db, &profile, &root.join("report"))?;
    println!("{result}");
    Ok(())
}
