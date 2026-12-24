//! The DAG describes artifact dependencies. A plan never starts a design job.
use crate::tools::Tools;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    Rtl,
    Netlist,
    Gds,
}

impl Start {
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "rtl" => Ok(Self::Rtl),
            "netlist" => Ok(Self::Netlist),
            "gds" => Ok(Self::Gds),
            _ => Err("Expected rtl, netlist or gds.".into()),
        }
    }
}

fn step(
    id: &str,
    owner: &str,
    needs: &[&str],
    requires: &[&str],
    produces: &str,
    capability: &str,
) -> Value {
    json!({"id":id,"tool":owner,"depends_on":needs,"requires":requires,"produces":produces,
           "capability":capability,"execution":"NOT_RUN"})
}

pub fn plan(from: Start, tools: &Tools) -> Value {
    let available = |found: bool| if found { "CLI_FOUND" } else { "CLI_MISSING" };
    let mut stages = Vec::new();
    if from == Start::Rtl {
        stages.push(step(
            "synthesis",
            "frontend",
            &[],
            &["rtl", "constraints", "library"],
            "mapped_netlist",
            "PLANNED",
        ));
    }
    if from != Start::Gds {
        stages.extend([
            step(
                "placement",
                "backend",
                if from == Start::Rtl {
                    &["synthesis"]
                } else {
                    &[]
                },
                &["mapped_netlist", "cell_geometry", "floorplan"],
                "placed_def",
                available(!tools.backend.is_empty()),
            ),
            // The implementation project consumes a mapped netlist. Its signal
            // route is independent of the planned production CTS branch.
            step(
                "signal_routing",
                "backend",
                &["placement"],
                &[
                    "mapped_netlist",
                    "cell_geometry",
                    "placed_def",
                    "routing_rules",
                ],
                "physical.json",
                available(!tools.backend.is_empty()),
            ),
            step(
                "stream_out",
                "SiliconForge",
                &["signal_routing"],
                &[
                    "physical.json",
                    "placed_def",
                    "route_report",
                    "routing_rules",
                    "layer_map",
                    "cell_gds",
                ],
                "gds",
                available(!tools.layout.is_empty()),
            ),
            step(
                "clock_tree",
                "backend",
                &["placement"],
                &["timing_library", "constraints"],
                "clock_def",
                "PLANNED",
            ),
            step(
                "routing",
                "backend",
                &["clock_tree"],
                &["routing_rules"],
                "routed_def",
                "PLANNED",
            ),
            step(
                "timing",
                "timing",
                &["routing"],
                &["constraints", "parasitics"],
                "timing_report",
                "PLANNED",
            ),
            step(
                "production_stream_out",
                "SiliconForge",
                &["routing"],
                &[
                    "routed_def",
                    "layer_map",
                    "cell_gds",
                    "production_technology",
                ],
                "production_gds",
                "PLANNED",
            ),
        ]);
    }
    stages.extend([
        step(
            "inspect",
            "SiliconForge",
            if from == Start::Gds {
                &[]
            } else {
                &["stream_out"]
            },
            &["gds"],
            "layout_summary",
            available(!tools.layout.is_empty()),
        ),
        step(
            "drc",
            "SiliconForge + Calibre",
            &["inspect"],
            &["gds", "pdk_profile", "drc_deck", "eda_host"],
            "drc_report",
            "EXTERNAL_REQUIRED",
        ),
        step(
            "lvs",
            "SiliconForge + Calibre",
            &["inspect"],
            &[
                "gds",
                "pdk_profile",
                "lvs_deck",
                "reference_cdl",
                "eda_host",
            ],
            "lvs_report",
            "EXTERNAL_REQUIRED",
        ),
        step(
            "erc",
            "SiliconForge + Calibre",
            &["lvs"],
            &["erc.db", "lvs.log", "erc_checks", "pdk_profile"],
            "erc_report",
            "PROFILE_DEPENDENT",
        ),
        step(
            "review",
            "human",
            if from == Start::Gds {
                &["drc", "lvs", "erc"]
            } else {
                &["drc", "lvs", "erc", "timing"]
            },
            &["bound_reports", "waiver_records"],
            "review_record",
            "HUMAN_REQUIRED",
        ),
    ]);
    let mut result = json!({
        "schema": "rtl2gds.plan.v1",
        "from": match from {Start::Rtl=>"rtl", Start::Netlist=>"netlist", Start::Gds=>"gds"},
        "stages": stages,
        "end_to_end_supported": false,
        "human_approval": "PENDING",
        "release_allowed": false
    });
    result["row_verification"] = json!({
        "scope":"fixed_standard_cell_row",
        "project_schema":"siliconforge.row-project.v1",
        "requires":["row","library","pinned_block_profile","reference_cdl","erc_checks","calibre"],
        "cli":["siliconforge","row-flow","PROJECT.json","NEW_RUN_DIR"],
        "mcp":["siliconforge","mcp","--row-project","PROJECT.json","NEW_RUN_DIR"],
        "mcp_initial_tools":["build_status","run_row_flow"],
        "outputs":["row-result.json","trial-N/layout.gds","trial-N/verification"],
        "maximum_trials":3,
        "execution":"NOT_RUN"
    });
    if from != Start::Gds {
        // Describe the host-bound SiliconForge entry points only. Tool
        // discovery cannot attest a binary's version, install layout or inputs.
        result["implementation"] = json!({
            "scope": "mapped_netlist_signal_routing_only",
            "project_schema": "siliconforge.implementation.v1",
            "example": "examples/physical/project.json",
            "cli": ["siliconforge","implement","PROJECT.json","NEW_RUN_DIR"],
            "mcp": ["siliconforge","mcp","--project","PROJECT.json","NEW_RUN_DIR"],
            "mcp_initial_tools": ["build_status", "run_backend"],
            "stages": ["placement", "signal_routing", "stream_out"],
            "outputs": ["placed.def","physical.json","routed.def","upper_layers.lef",
                        "report.json","layout.gds","build.json"],
            "production_stages_planned": ["clock_tree","routing","timing","production_stream_out"],
            "signoff": {
                "demo_allowed": false,
                "requires_full_layout_profile": true,
                "drc": "NOT_RUN",
                "lvs": "NOT_RUN"
            }
        });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    #[test]
    fn all_entry_points_are_topological_and_nonexecuting() {
        for from in [Start::Rtl, Start::Netlist, Start::Gds] {
            let p = plan(from, &Tools::default());
            let mut seen = BTreeSet::new();
            for s in p["stages"].as_array().unwrap() {
                for dep in s["depends_on"].as_array().unwrap() {
                    assert!(seen.contains(dep.as_str().unwrap()));
                }
                assert!(seen.insert(s["id"].as_str().unwrap()));
                assert_eq!(s["execution"], "NOT_RUN");
            }
            assert_eq!(seen.contains("synthesis"), from == Start::Rtl);
            assert_eq!(seen.contains("routing"), from != Start::Gds);
            assert_eq!(seen.contains("signal_routing"), from != Start::Gds);
            assert_eq!(p.get("implementation").is_some(), from != Start::Gds);
            assert_eq!(p["end_to_end_supported"], false);
            assert!(seen.contains("erc"));
            assert_eq!(p["row_verification"]["execution"], "NOT_RUN");
            assert!(seen.contains("lvs") && seen.contains("drc") && seen.contains("review"));
            assert_eq!(p["release_allowed"], false);
        }
        assert!(Start::parse("shell").is_err());
    }

    #[test]
    fn signal_implementation_needs_no_cts_and_grants_no_signoff() {
        for layout in [false, true] {
            for backend in [false, true] {
                let tools = Tools {
                    layout: layout.then(|| "siliconforge".into()).into_iter().collect(),
                    backend: backend
                        .then(|| "rtl2gds-backend".into())
                        .into_iter()
                        .collect(),
                };
                let p = plan(Start::Netlist, &tools);
                let stage = |id: &str| {
                    p["stages"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|s| s["id"] == id)
                        .unwrap()
                };
                let found = |ok: bool| if ok { "CLI_FOUND" } else { "CLI_MISSING" };
                assert_eq!(stage("signal_routing")["capability"], found(backend));
                assert_eq!(stage("signal_routing")["depends_on"], json!(["placement"]));
                assert_eq!(stage("stream_out")["capability"], found(layout));
                assert_eq!(stage("stream_out")["depends_on"], json!(["signal_routing"]));
                assert_eq!(stage("inspect")["depends_on"], json!(["stream_out"]));
                for id in ["clock_tree", "routing", "timing", "production_stream_out"] {
                    assert_eq!(stage(id)["capability"], "PLANNED");
                }
                for id in ["drc", "lvs"] {
                    assert_eq!(stage(id)["capability"], "EXTERNAL_REQUIRED");
                    assert_eq!(stage(id)["execution"], "NOT_RUN");
                }
                assert_eq!(stage("review")["capability"], "HUMAN_REQUIRED");
                assert_eq!(p["implementation"]["signoff"]["demo_allowed"], false);
                assert_eq!(p["release_allowed"], false);
            }
        }
    }
}
