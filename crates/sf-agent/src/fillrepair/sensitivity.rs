//! Project the measured layer-average fill penalty onto a new route. This
//! ranks unfilled candidates only. A new fill and extraction remain mandatory.
use super::*;

pub(super) struct Profile {
    dbu: u64,
    rates: BTreeMap<String, f64>,
}

impl Profile {
    pub(super) fn from_pex(pex: &Value) -> Result<Self> {
        let dbu = pex["dbu_per_micron"]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or("Invalid PEX units")?;
        let mut rates = BTreeMap::new();
        for (layer, row) in pex["layers"]
            .as_object()
            .ok_or("Missing layer extraction")?
        {
            let delta = row["delta_ff"].as_f64().ok_or("Missing layer delta")?;
            let length = row["wire_um"].as_f64().ok_or("Missing layer length")?;
            if delta < 0. || length <= 0. || !(delta / length).is_finite() {
                return Err("Invalid incremental capacitance rate".into());
            }
            rates.insert(layer.clone(), delta / length);
        }
        if rates.is_empty() {
            return Err("Empty layer extraction".into());
        }
        Ok(Self { dbu, rates })
    }

    pub(super) fn describe(&self, binding: &Value) -> Value {
        json!({"method":"checked_layer_delta_ff_per_um","dbu_per_micron":self.dbu,
            "rates_ff_per_um":self.rates,"source_checked_sha256":binding["checked_sha256"],
            "source_pex_sha256":binding["pex_sha256"],"refinement_limit":1,
            "candidate_fill_extracted":false,"release_allowed":false})
    }

    fn caps(&self, build: &Value) -> Result<sf_sta::WireCaps> {
        if build["dbu_per_micron"] != self.dbu {
            return Err("Route units changed".into());
        }
        let mut caps = sf_sta::WireCaps::new();
        for w in build["wires"].as_array().ok_or("Missing route wires")? {
            let kind = w["kind"].as_str().ok_or("Missing wire kind")?;
            let axis = match kind {
                "access" | "trunk" => 0,
                "escape" => 1,
                _ => continue,
            };
            let layer: [i32; 2] =
                serde_json::from_value(w["layer"].clone()).map_err(|_| "Invalid layer")?;
            let rect: [i32; 4] =
                serde_json::from_value(w["rect"].clone()).map_err(|_| "Invalid wire")?;
            let rate = self
                .rates
                .get(&format!("{}/{}", layer[0], layer[1]))
                .ok_or("Unmeasured route layer")?;
            let length = rect[axis].abs_diff(rect[axis + 2]);
            let net = w["net"].as_str().ok_or("Missing wire net")?;
            let cap = f64::from(length) * rate / self.dbu as f64;
            if caps
                .insert((net.to_owned(), kind.to_owned(), layer, rect), cap)
                .is_some()
            {
                return Err("Duplicate projected route segment".into());
            }
        }
        Ok(caps)
    }

    pub(super) fn assess(
        &self,
        first: bool,
        p: &Value,
        tech: &Value,
        state: &Value,
        lib: &[u8],
        sdc: &str,
    ) -> Result<Value> {
        let s = &state["synth"];
        let b = &state["build"];
        let t = sf_sta::analyze_after_fill(s, b, lib, sdc, self.caps(b)?)?;
        let mut row = json!({"scope":"layer_average_sensitivity_only","available":true,
            "release_allowed":false,"requires_postfill_recheck":true,"layout_sha256":b["layout_sha256"],
            "mapped_sha256":s["mapped_sha256"],"sdc_sha256":t["sdc_sha256"],
            "library_sha256":t["library_sha256"],"max_cap_violations":t["max_cap_violations"],
            "max_slew_violations":t["max_slew_violations"],"clamped_lookups":t["clamped_lookups"],
            "setup_violations":t["setup"]["violations"],"hold_violations":t["hold"]["violations"],
            "slow_pins_ps":t["slow_pins_ps"],"overloaded_pins_ff":t["overloaded_pins_ff"],
            "clamp_details":t["clamp_details"]});
        if first && t["status"] == "INCONCLUSIVE" {
            let suggestions = drive::recipes(p, s, &t, tech)?;
            if let Some(v) = suggestions.first() {
                // Only the absolute sizing delta is transferred. The first
                // candidate already includes its chosen weights and splits.
                let mut delta = BTreeMap::new();
                for (name, master) in v["electrical_eco"]["resize"]
                    .as_object()
                    .ok_or("Missing proposal")?
                {
                    if p["electrical_eco"]["resize"][name] != *master {
                        delta.insert(name, master);
                    }
                }
                row["resize_delta"] = json!(delta);
            }
        }
        Ok(row)
    }
}

pub(super) fn refine(seed: &Value, estimate: &Value) -> Option<Value> {
    let delta = estimate["resize_delta"].as_object()?;
    if estimate["available"] != true || delta.is_empty() || delta.len() > MAX_TARGETS {
        return None;
    }
    let mut next = seed.clone();
    for (name, master) in delta {
        next["electrical_eco"]["resize"][name] = master.clone();
    }
    // Recompute row demand after changing cell widths.
    for key in ["rows", "panel_rows", "panel_heights"] {
        next.as_object_mut()?.remove(key);
    }
    Some(next)
}

/// Tie breaker only after the normal pre-fill gate and corner checks.
pub(super) fn risk(row: &Value) -> (u64, u64, u64) {
    let n = |key: &str| row[key].as_u64().unwrap_or(u64::MAX);
    (
        n("setup_violations").saturating_add(n("hold_violations")),
        n("max_cap_violations").saturating_add(n("max_slew_violations")),
        n("clamped_lookups"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_uses_measured_layer_and_route_axis_in_the_actual_units() {
        let mut pex = json!({"dbu_per_micron":2000,"layers":{
            "5/7":{"delta_ff":1.25,"wire_um":5.},
            "9/0":{"delta_ff":0.5,"wire_um":4.}}});
        let profile = Profile::from_pex(&pex).unwrap();
        let mut build = json!({"dbu_per_micron":2000,"wires":[
            {"kind":"access","net":"a","rect":[-1000,0,1000,10],"layer":[5,7]},
            {"kind":"escape","net":"a","rect":[0,0,10,4000],"layer":[9,0]},
            {"kind":"trunk","net":"a","rect":[0,10,500,20],"layer":[5,7]},
            {"kind":"via","net":"a","rect":[0,0,8,8],"layer":[6,0]}]});
        let caps = profile.caps(&build).unwrap();
        assert_eq!(caps.len(), 3);
        assert_eq!(caps.values().sum::<f64>(), 0.5625);
        build["wires"][0]["layer"] = json!([5, 0]);
        assert!(profile.caps(&build).is_err());
        build["dbu_per_micron"] = json!(1000);
        assert!(profile.caps(&build).is_err());
        pex["layers"]["5/7"]["wire_um"] = json!(0);
        assert!(Profile::from_pex(&pex).is_err());
    }

    #[test]
    fn second_screen_preserves_bias_and_splits_and_never_claims_verification() {
        let seed = json!({"preserve_tree":true,"net_weights":{"wide":2},
            "rows":12,"panel_heights":[12],"panel_rows":8,
            "electrical_eco":{"mapped_sha256":"initial","split":{"old":3},"resize":{"a":"X2","b":"X4"}}});
        let mut report = json!({"available":true,"resize_delta":{"a":"X4","c":"X2"},
            "setup_violations":0,"hold_violations":0,"max_slew_violations":3,
            "max_cap_violations":0,"clamped_lookups":0});
        let candidate = refine(&seed, &report).unwrap();
        assert_eq!(
            candidate,
            json!({"preserve_tree":true,"net_weights":{"wide":2},
            "electrical_eco":{"mapped_sha256":"initial","split":{"old":3},
                              "resize":{"a":"X4","b":"X4","c":"X2"}}})
        );
        let before = risk(&report);
        assert!(before < risk(&Value::Null));
        report["max_slew_violations"] = json!(0);
        assert!(risk(&report) < before);
        report["available"] = json!(false);
        assert!(refine(&seed, &report).is_none());
        assert!(refine(&seed, &json!({"available":true,"resize_delta":{}})).is_none());
    }
}
