use serde_json::{Value, json};
use sf_core::{CellId, Point, Rect};
use sf_gds::{Document, Edit, Editor};
use std::collections::BTreeSet;
use std::env;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "siliconforge inspect [--details] INPUT.gds\nsiliconforge roundtrip INPUT.gds NEW.gds\nsiliconforge add-box INPUT.gds NEW.gds CELL LAYER DATATYPE X1 Y1 X2 Y2\nsiliconforge ai check CONFIG\nsiliconforge ai CONFIG MODE PROMPT [--model ID] [--layout INPUT.gds --cell CELL] [--allow-remote]\nsiliconforge mcp INPUT.gds [--output NEW.gds] [--config CONFIG] [--allow-remote]";

mod assistant;
mod details;
mod mcp;

fn report(document: &Document, detailed: bool) -> Value {
    let mut layers = BTreeSet::new();
    let mut cells = Vec::new();
    for (id, cell) in &document.layout().cells {
        layers.extend(cell.shapes.iter().map(|s| [s.layer, s.datatype]));
        layers.extend(cell.polygons.iter().map(|s| [s.layer, s.datatype]));
        layers.extend(cell.paths.iter().map(|s| [s.layer, s.datatype]));
        layers.extend(cell.texts.iter().map(|s| [s.layer, s.text_type]));
        let s: &sf_core::Summary = &document.summaries()[id];
        let mut item = json!({
            "name": id.0, "top": s.top, "local_rectangles": cell.shapes.len(),
            "local_polygons":cell.polygons.len(), "local_paths":cell.paths.len(), "local_texts":cell.texts.len(),
            "local_instances": cell.instances.len(),
            "local_arrays":cell.instances.iter().filter(|i|i.array.is_some()).count(),
            "local_placements":cell.instances.iter().map(|i|i.multiplicity()).sum::<u64>(),
            "rectangle_occurrences": s.occurrences, "polygon_occurrences":s.polygon_occurrences,
            "path_occurrences":s.path_occurrences, "text_occurrences":s.text_occurrences,
            "bbox_estimated":s.bbox_estimated,
            "bbox_dbu": s.bbox.map(|b| [b.min.x, b.min.y, b.max.x, b.max.y]),
        });
        if detailed {
            item["details"] = details::cell(document, id, cell);
        }
        cells.push(item);
    }
    json!({
        "schema": "siliconforge.layout.summary.v1",
        "tool_version": env!("CARGO_PKG_VERSION"),
        "library": document.name(),
        "dbu_m": document.dbu_m(),
        "layers": layers,
        "cells": cells,
        "electrical_semantics": "Unknown",
        "verification": {"drc": "NOT_RUN", "lvs": "NOT_RUN"}
    })
}

type Failure = (&'static str, String);

fn io_error(err: io::Error) -> Failure {
    ("Io", err.to_string())
}

fn load(path: &Path) -> Result<Document, Failure> {
    let data = fs::read(path).map_err(io_error)?;
    sf_gds::decode(&data).map_err(|e| (e.code(), e.to_string()))
}

fn run() -> Result<(), Failure> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let value = match args.as_slice() {
        [op, rest @ ..] if op == "ai" => assistant::execute(rest)?,
        [op, rest @ ..] if op == "mcp" => return mcp::serve(rest),
        [arg] if arg == "--help" || arg == "-h" => {
            writeln!(io::stdout(), "{USAGE}").map_err(io_error)?;
            return Ok(());
        }
        [op, input] if op == "inspect" && input != "--details" => {
            report(&load(input.as_ref())?, false)
        }
        [op, flag, input] if op == "inspect" && flag == "--details" => {
            report(&load(input.as_ref())?, true)
        }
        [op, input, output] if op == "roundtrip" => {
            let doc = load(input.as_ref())?;
            let data = doc.encode();
            let copy = sf_gds::decode(&data).map_err(|e| (e.code(), e.to_string()))?;
            if doc != copy {
                return Err(("Mismatch", "GDSII round-trip mismatch".into()));
            }
            let mut file = File::create_new(output).map_err(io_error)?;
            file.write_all(&data).map_err(io_error)?;
            file.sync_all().map_err(io_error)?;
            json!({"operation": "roundtrip", "bytes_written": data.len(), "snapshot_equal": true})
        }
        [op, input, output, cell, layer, datatype, x1, y1, x2, y2] if op == "add-box" => {
            let coord = |v: &std::ffi::OsString| {
                v.to_string_lossy()
                    .parse::<i32>()
                    .map(i64::from)
                    .map_err(|_| ("Usage", USAGE.into()))
            };
            let number = |v: &std::ffi::OsString| {
                v.to_string_lossy()
                    .parse::<u16>()
                    .map_err(|_| ("Usage", USAGE.into()))
            };
            let mut editor = Editor::new(load(input.as_ref())?);
            let cell = CellId(cell.to_string_lossy().into_owned());
            let rect = Rect {
                min: Point {
                    x: coord(x1)?,
                    y: coord(y1)?,
                },
                max: Point {
                    x: coord(x2)?,
                    y: coord(y2)?,
                },
            };
            editor
                .apply(
                    &cell,
                    Edit::Box {
                        layer: number(layer)?,
                        datatype: number(datatype)?,
                        rect,
                    },
                )
                .map_err(|e| ("InvalidEdit", e))?;
            let bytes =
                sf_gds::save_copy(editor.document(), output.as_ref()).map_err(|e| ("Io", e))?;
            json!({"operation":"add-box","cell":cell.0,"bytes_written":bytes})
        }
        [op, ..] if op != "inspect" && op != "roundtrip" && op != "add-box" => {
            return Err((
                "Unsupported",
                format!("unsupported command {}", op.to_string_lossy()),
            ));
        }
        _ => return Err(("Usage", USAGE.into())),
    };
    writeln!(io::stdout(), "{value:#}").map_err(io_error)
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, message)) => {
            let _ = writeln!(
                io::stderr(),
                "{}",
                json!({"error": code, "message": message})
            );
            ExitCode::FAILURE
        }
    }
}
