use std::path::Path;
fn main() -> Result<(), String> {
    let args = std::env::args_os().collect::<Vec<_>>();
    if args.len() != 4 {
        return Err("Expected DB, power profile and new output directory".into());
    }
    let v = sf_power::analyze(
        Path::new(&args[1]),
        Path::new(&args[2]),
        Path::new(&args[3]),
    )?;
    println!("{v}");
    Ok(())
}
