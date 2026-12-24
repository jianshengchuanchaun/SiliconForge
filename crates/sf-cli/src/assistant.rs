use super::{Failure, USAGE, load};
use serde_json::{Value, json};
use sf_ai::{CellContext, Config, Mode};
use sf_core::CellId;
use std::ffi::OsString;

pub fn error(e: String) -> Failure {
    ("AI", e)
}
pub fn execute(args: &[OsString]) -> Result<Value, Failure> {
    let usage = || ("Usage", USAGE.into());
    if let [check, path] = args
        && check == "check"
    {
        let config = Config::load(path.as_ref()).map_err(error)?;
        return Ok(
            json!({"valid":true,"default":config.default_id(),"models":config.models().iter().map(|m|json!({"id":m.id,"model":m.model,"local":m.local(),"key_env":m.key_env})).collect::<Vec<_>>(),"network_used":false}),
        );
    }
    let [file, mode, prompt, opts @ ..] = args else {
        return Err(usage());
    };
    let cfg = Config::load(file.as_ref()).map_err(error)?;
    let mode = Mode::parse(&mode.to_string_lossy()).map_err(error)?;
    let (mut model, mut layout, mut cell, mut remote) = (None, None, None, false);
    let mut args = opts.iter();
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--model") if model.is_none() => {
                model = Some(args.next().and_then(|s| s.to_str()).ok_or_else(usage)?)
            }
            Some("--layout") if layout.is_none() => layout = Some(args.next().ok_or_else(usage)?),
            Some("--cell") if cell.is_none() => {
                cell = Some(CellId(
                    args.next()
                        .ok_or_else(usage)?
                        .to_string_lossy()
                        .into_owned(),
                ))
            }
            Some("--allow-remote") if !remote => remote = true,
            _ => return Err(usage()),
        }
    }
    let context = match (layout, cell) {
        (Some(p), Some(c)) => Some(CellContext::new(&load(p.as_ref())?, &c).map_err(error)?),
        (None, None) => None,
        _ => return Err(usage()),
    };
    cfg.run_with_cell(mode, &prompt.to_string_lossy(), model, context, remote)
        .map_err(error)
}
