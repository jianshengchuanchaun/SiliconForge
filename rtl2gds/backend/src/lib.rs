//! Deterministic standard-cell placement and optional signal routing.
#![forbid(unsafe_code)]
pub type Result<T> = std::result::Result<T, String>;

pub mod db;
mod def;
mod detail;
mod floorplan;
mod global;
mod lef;
mod legalize;
mod lexer;
pub mod route;
mod verilog;

pub use db::{Design, Floorplan, Location, Options};
pub use legalize::check as check_placement;

/// The only constructor runs connectivity checks and validates row legality.
#[derive(Debug)]
pub struct Placement {
    design: Design,
    floorplan: Floorplan,
    locations: Vec<Location>,
    initial_hpwl2: i64,
    final_hpwl2: i64,
    swaps: usize,
}

impl Placement {
    pub fn design(&self) -> &Design {
        &self.design
    }
    pub fn floorplan(&self) -> &Floorplan {
        &self.floorplan
    }
    pub fn locations(&self) -> &[Location] {
        &self.locations
    }
    pub fn def(&self) -> String {
        def::render(self)
    }
    pub fn report_json(&self) -> String {
        let d = &self.design;
        let fp = &self.floorplan;
        let used: i64 = d.cells.iter().map(|c| c.width_sites).sum();
        let area = fp.cols * fp.rows;
        let (mx, my) = fp.origin;
        let (dx, dy) = fp.die;
        // Input identifiers are restricted to ASCII letters, digits and '_'.
        format!(
            concat!(
                "{{\n",
                "  \"schema_version\": 1,\n",
                "  \"stage\": \"placed\",\n",
                "  \"design\": \"{}\",\n",
                "  \"instances\": {}, \"nets\": {}, \"ports\": {},\n",
                "  \"dbu_per_micron\": {},\n",
                "  \"die_dbu\": [0, 0, {}, {}],\n",
                "  \"core_dbu\": [{}, {}, {}, {}],\n",
                "  \"rows\": {}, \"sites_per_row\": {},\n",
                "  \"used_sites\": {}, \"capacity_sites\": {},\n",
                "  \"utilization_pct\": {:.6},\n",
                "  \"legal\": true,\n",
                "  \"hpwl_model\": \"cell_centers_and_io\",\n",
                "  \"hpwl_before_swaps_dbu\": {:.1}, \"hpwl_dbu\": {:.1},\n",
                "  \"accepted_swaps\": {}, \"routed\": false\n",
                "}}\n"
            ),
            d.name,
            d.cells.len(),
            d.nets.len(),
            fp.ports.iter().flatten().count(),
            d.lib.dbu,
            dx,
            dy,
            mx,
            my,
            dx - mx,
            dy - my,
            fp.rows,
            fp.cols,
            used,
            area,
            100.0 * used as f64 / area as f64,
            self.initial_hpwl2 as f64 / 2.0,
            self.final_hpwl2 as f64 / 2.0,
            self.swaps
        )
    }
}

/// Place a flat structural Verilog module using one combined LEF string.
pub fn place(lef_text: &str, netlist: &str, options: Options) -> Result<Placement> {
    let library = lef::read(lef_text).map_err(|e| format!("LEF: {e}"))?;
    let design = verilog::read(netlist, library).map_err(|e| format!("Verilog: {e}"))?;
    let floorplan = floorplan::build(&design, options)?;
    let targets = global::place(&design, &floorplan);
    let mut locations = legalize::place(&design, &floorplan, &targets)?;
    check_placement(&design, &floorplan, &locations)?;
    let initial_hpwl2 = detail::hpwl2(&design, &floorplan, &locations);
    let swaps = detail::improve(&design, &floorplan, &mut locations);
    check_placement(&design, &floorplan, &locations)?;
    let final_hpwl2 = detail::hpwl2(&design, &floorplan, &locations);
    Ok(Placement {
        design,
        floorplan,
        locations,
        initial_hpwl2,
        final_hpwl2,
        swaps,
    })
}
