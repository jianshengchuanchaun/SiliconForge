use serde_json::{Value, json};
use sf_core::{CellId, Point, Rect};
use sf_gds::{Document, Edit, Editor};
use std::env;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

mod agents;

const USAGE: &str = "siliconforge inspect [--details] INPUT.gds
siliconforge verify-geometry INPUT.gds CELL
siliconforge review-status INPUT.gds
siliconforge stream-out ROUTED_DIR CELLS.gds ROUTE.json STREAM.json NEW.gds
siliconforge implement PROJECT.json NEW_RUN_DIR
siliconforge synth RTL.v MAP.json
siliconforge compile PROJECT.json NEW_RUN_DIR
siliconforge rtl-flow PLAN.json NEW_RUN_DIR --adapter TRUSTED.py SHA256
siliconforge counter-flow PLAN.json NEW_RUN_DIR --adapter TRUSTED.py SHA256
siliconforge agent plan TASK
siliconforge agent probe CODEX
siliconforge agent run PROJECT_OR_CANDIDATE_DB NEW_DIR TASK [--codex EXE] [--qwen-server EXE --qwen-weights GGUF] [--reference TRUSTED_DB]
siliconforge db path-trace DB REVISION_SHA256 GDS_SHA256 pre|post hold|setup [CORNER]
siliconforge db preview-hold VERIFIED_DB TARGET_PS
siliconforge db plan-hold VERIFIED_DB NEW_DIR TARGET_PS
siliconforge db preview-eco VERIFIED_DB TARGET_PS
siliconforge db plan-eco VERIFIED_DB NEW_DIR TARGET_PS
siliconforge feedback eco TRIAL NEW_DIR TARGET_PS ADAPTER SHA256 --authorize-verify [--jobs 1|2|3]
siliconforge db mcmm DB HOLD_PS SETUP_NS [ALTERNATE_SDC SHA256]
siliconforge db backannotate-mcmm DB PLAN OUT HOLD_PS SETUP_NS
siliconforge db layout-diff BASE_DB BASE_HEAD BASE_GDS_SHA256 NEW_DB NEW_HEAD NEW_GDS_SHA256
siliconforge feedback hold TRIAL NEW_DIR TARGET_PS ADAPTER.py SHA256 --authorize-verify [--jobs 1|2|3]
siliconforge feedback hold-review TRIAL EXISTING_DIR
siliconforge db tune-timing DB NEW_DIR CANDIDATES
siliconforge db check-rtl SOURCE.v
siliconforge db testbench SOURCE.v NEW_DIR [--top NAME] [--cycles N | --vectors FILE]
siliconforge db four-rtl SOURCE.v NEW_DIR [--top NAME] [--cycles N | --vectors FILE]
siliconforge db four-gate DB NEW_DIR [--cycles N | --vectors FILE]
siliconforge db simulate-sdf DB NEW_DIR [--sdf FILE] [--corner NAME] [--cycles N | --vectors FILE]
siliconforge db verify-suite DB NEW_DIR [--cycles N | --vectors FILE] [--sdf FILE] [--corner NAME] [--map FILE]
siliconforge db localize DB NEW_DIR --proof PROOF_DIR
siliconforge db repair-logic DB NEW_DIR (--reference CLEAN_DB | --fault wrong-gate|swap-outputs|missing-via)
siliconforge db simulate-rtl SOURCE.v NEW_DIR [--top NAME] [--cycles N | --vectors FILE.json]
siliconforge db simulate-gate DB NEW_DIR [--cycles N | --vectors FILE.json]
siliconforge db equiv-synth DB NEW_DIR [--map STATE_MAP.json]
siliconforge db equiv-route DB NEW_DIR [--map STATE_MAP.json]
siliconforge db formal DB STATE_MAP.json NEW_DIR
siliconforge db power DB DC_PROFILE.json NEW_DIR
siliconforge db power-eco DB POLICY.json NEW_DIR
siliconforge db access-eco VERIFIED_DB POLICY.json NEW_DIR
siliconforge db hold-eco DB POLICY.json NEW_DIR
siliconforge db pex VERIFIED_DB RECEIPT.json NEW_DIR
siliconforge db pex-routed VERIFIED_DB RECEIPT.json NEW_DIR
siliconforge db backannotate VERIFIED_DB CORNERS.json NEW_DIR
siliconforge db postfill VERIFIED_DB NEW_DIR
siliconforge db tune-postfill VERIFIED_DB NEW_DIR CANDIDATES
siliconforge feedback auto TRIAL NEW_DIR CANDIDATES ADAPTER.py SHA256 --authorize-verify
siliconforge feedback inspect TRIAL NEW.json [--plan PLAN.json]
siliconforge feedback compare TRIAL CANDIDATE NEW.json [--plan PLAN.json]
siliconforge feedback repair TRIAL PLAN.json NEW_DIR ADAPTER.py SHA256 --authorize-verify
siliconforge mcp --counter-project PROJECT.json NEW_RUN_DIR
siliconforge db init PROJECT.json NEW_DB
siliconforge db build PROJECT.json NEW_DIR
siliconforge db explore NEW_DIR PROJECT.json [PROJECT.json ...]
siliconforge db tune DB NEW_DIR NET_BUDGET
siliconforge db modules
siliconforge db status DB
siliconforge db query DB OBJECT_ID [REVISION]
siliconforge db changes DB REVISION
siliconforge db step DB PHASE HEAD ACTOR
siliconforge db verify DB HEAD RESULT.json SHA256 MARKERS_SHA256
siliconforge mcp --design-db DB [--allow-step PHASE ACTOR | --allow-analysis verify-suite|four-gate|simulate-sdf|equiv-synth|equiv-route|simulate-gate|formal|power|backannotate|pex|pex-routed|hold-eco|power-eco|access-eco INPUT SHA256 NEW_DIR]
siliconforge row-plan PLAN.json
siliconforge row-assemble PLAN.json CELLS.gds NEW.gds
siliconforge row-flow PROJECT.json NEW_RUN_DIR [--eda-host USER@HOST]
siliconforge mcp --row-project PROJECT.json NEW_RUN_DIR [--eda-host USER@HOST]
siliconforge close-loop PLAN.json NEW_RUN_DIR [--eda-host USER@HOST]
siliconforge mcp --project PROJECT.json NEW_RUN_DIR [--pdk-template TEMPLATE.json | --signoff-profile PROFILE.json] [--eda-host USER@HOST] [--source NETLIST.cdl]
siliconforge check-layers INPUT.gds MAP.layermap|-
siliconforge roundtrip INPUT.gds NEW.gds
siliconforge add-box INPUT.gds NEW.gds CELL LAYER DATATYPE X1 Y1 X2 Y2
siliconforge ai check CONFIG
siliconforge ai CONFIG MODE PROMPT [--model ID] [--layout INPUT.gds --cell CELL] [--allow-remote]
siliconforge pdk-check PROFILE.json [--source NETLIST.cdl]
siliconforge bind-layout INPUT.gds TEMPLATE.json NEW_PROFILE_DIR [--source NETLIST.cdl]
siliconforge signoff INPUT.gds PROFILE.json [--mode drc|lvs|both|repair] [--eda-host USER@HOST] [--source NETLIST.cdl]
siliconforge compare-drc OLD_RUN NEW_RUN
siliconforge mcp INPUT.gds [--compare-drc OLD_RUN NEW_RUN] [--signoff-profile PROFILE.json [--eda-host USER@HOST] [--source NETLIST.cdl] [--allow-repair]] [--layermap MAP.layermap] [--output NEW.gds] [--config CONFIG] [--allow-remote]";

mod assistant;
mod comparison;
mod design;
mod details;
mod layermap;
mod logic;
mod mcp;
mod repair;
mod signoff;

fn report(document: &Document, detailed: bool) -> Value {
    let mut cells = Vec::new();
    for (id, cell) in &document.layout().cells {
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
        "stream_version":document.stream_version(),"block_padded":document.block_padded(),
        "dbu_m": document.dbu_m(),
        "layers": layermap::used_pairs(document),
        "cells": cells,
        "electrical_semantics": "Unknown",
        "verification": {"drc": "NOT_RUN", "lvs": "NOT_RUN"}
    })
}

// This check only sees the input snapshot. No geometry result or model response
// can establish signoff or supply a human release decision.
fn review_status(doc: &Document) -> Value {
    let top_cells: Vec<_> = doc
        .summaries()
        .iter()
        .filter(|(_, summary)| summary.top)
        .map(|(id, _)| &id.0)
        .collect();
    json!({
        "schema": "siliconforge.review.v1",
        "library": doc.name(),
        "top_cells": top_cells,
        "verification": {"drc": "NOT_RUN", "lvs": "NOT_RUN"},
        "reports": {"drc": null, "lvs": null},
        "human_approval": "PENDING",
        "release_allowed": false,
        "blockers": ["DRC_NOT_RUN", "LVS_NOT_RUN", "HUMAN_APPROVAL_PENDING"]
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
        [op, rest @ ..] if op == "agent" => agents::execute(rest).map_err(|e| ("Agent", e))?,
        [op, rest @ ..] if op == "db" => design::cli(rest).map_err(|e| ("Design", e))?,
        [op, ..] if matches!(op.to_str(), Some("pdk-check" | "signoff" | "propose-metal")) => {
            signoff::execute(&args)?
        }
        [op, dir, cells, route, stream, output] if op == "stream-out" => sf_physical::stream_out(
            dir.as_ref(),
            cells.as_ref(),
            route.as_ref(),
            stream.as_ref(),
            output.as_ref(),
        )
        .map_err(|e| ("Physical", e))?,
        [op, rtl, map] if op == "synth" => {
            sf_physical::synthesis::synthesize(rtl.as_ref(), map.as_ref())
                .map_err(|e| ("Synthesis", e))?
        }
        [op, project, out] if op == "compile" => {
            sf_physical::fabric::compile(project.as_ref(), out.as_ref())
                .map_err(|e| ("Fabric", e))?
        }
        [op, plan] if op == "row-plan" => {
            sf_physical::row::preview(plan.as_ref()).map_err(|e| ("Row", e))?
        }
        [op, plan, lib, out] if op == "row-assemble" => {
            sf_physical::row::assemble(plan.as_ref(), lib.as_ref(), out.as_ref())
                .map_err(|e| ("Row", e))?
        }
        [op, project, dir] if op == "implement" => {
            sf_physical::project::Project::bind(project.as_ref())
                .and_then(|p| p.run(dir.as_ref()))
                .map_err(|e| ("Physical", e))?
        }
        [op, layout, template, output, opts @ ..] if op == "bind-layout" => {
            let source = match opts {
                [] => None,
                [flag, name] if flag == "--source" => Some(Path::new(name)),
                _ => return Err(("Usage", USAGE.into())),
            };
            signoff::bind_layout(
                layout.as_ref(),
                template.as_ref(),
                output.as_ref(),
                source,
                env::var("SF_EXPECT_PROFILE_SHA256").ok().as_deref(),
                env::var("SF_EXPECT_GDS_SHA256").ok().as_deref(),
            )
            .map_err(|e| ("Profile", e))?
        }
        [op, old, new] if op == "compare-drc" => {
            comparison::compare(old.as_ref(), new.as_ref()).map_err(|e| ("Comparison", e))?
        }
        [op, opts @ ..] if op == "feedback" => signoff::feedback(opts)?,
        [op, plan, out, opts @ ..] if op == "close-loop" => {
            signoff::closure(plan.as_ref(), out.as_ref(), opts, None)?
        }
        [op, plan, out, opts @ ..] if op == "row-flow" => {
            let pin = signoff::row_pin(plan.as_ref())?;
            signoff::closure(plan.as_ref(), out.as_ref(), opts, Some(&pin))?
        }
        [op, plan, out, flag, driver, pin]
            if (op == "rtl-flow" || op == "counter-flow") && flag == "--adapter" =>
        {
            signoff::counter_flow(plan.as_ref(), out.as_ref(), driver, pin)?
        }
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
        [op, input, cell] if op == "verify-geometry" => {
            let id = CellId(cell.to_string_lossy().into_owned());
            sf_ai::verify_cell(&load(input.as_ref())?, &id).map_err(|e| ("Geometry", e))?
        }
        [op, input] if op == "review-status" => review_status(&load(input.as_ref())?),
        [op, input, map] if op == "check-layers" => {
            let doc = load(input.as_ref())?;
            if map == "-" {
                layermap::check_reader(&doc, io::stdin().lock())?
            } else {
                layermap::check(&doc, map.as_ref())?
            }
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
        [op, ..]
            if !matches!(
                op.to_str(),
                Some(
                    "inspect"
                        | "verify-geometry"
                        | "review-status"
                        | "check-layers"
                        | "roundtrip"
                        | "add-box"
                )
            ) =>
        {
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
