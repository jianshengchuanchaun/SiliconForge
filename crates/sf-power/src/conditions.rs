//! Resolve a complete operating point before extracting the on-die geometry.
//! All unit conversions are local to this module. DC limits are inputs at T.
use super::{Layer, Model, Result, finite};
use serde::{
    Deserialize, Deserializer,
    de::{Error, MapAccess, Visitor},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    marker::PhantomData,
};

/// Do not let a duplicate net/instance silently override another entry.
pub(super) fn unique<'de, D: Deserializer<'de>, V: Deserialize<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<String, V>, D::Error> {
    struct Entries<V>(PhantomData<V>);
    impl<'de, V: Deserialize<'de>> Visitor<'de> for Entries<V> {
        type Value = BTreeMap<String, V>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a table with distinct names")
        }
        fn visit_map<M: MapAccess<'de>>(
            self,
            mut map: M,
        ) -> std::result::Result<Self::Value, M::Error> {
            let mut result = BTreeMap::new();
            while let Some((key, value)) = map.next_entry()? {
                if result.insert(key, value).is_some() {
                    return Err(M::Error::custom("duplicate key in power table"));
                }
            }
            Ok(result)
        }
    }
    d.deserialize_map(Entries(PhantomData))
}

pub(super) fn present<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<OperatingPoint>, D::Error> {
    OperatingPoint::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Contact {
    pub id: String,
    pub layer: Layer,
    pub xy_dbu: [i32; 2],
    pub contact_ohm: f64,
    pub package_ohm: f64,
    pub max_dc_ma: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Activity {
    leakage_ua: f64,
    internal_ua: f64,
    load_ff: f64,
    rises_per_cycle: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Material {
    layer: Layer,
    material: String,
    alpha_per_c: f64,
    valid_min_c: f64,
    valid_max_c: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OperatingPoint {
    frequency_mhz: f64,
    reference_c: f64,
    operating_c: f64,
    dc_limits_c: f64,
    materials: [Material; 7],
    #[serde(deserialize_with = "unique")]
    pub contacts: BTreeMap<String, Vec<Contact>>,
    #[serde(deserialize_with = "unique")]
    activity: BTreeMap<String, Activity>,
}

fn nonnegative(v: f64) -> bool {
    (0.0..=1e9).contains(&v)
}

impl OperatingPoint {
    fn scale(&self, layer: Layer, resistance: &mut f64) -> Result<Value> {
        let mat = self
            .materials
            .iter()
            .find(|r| r.layer == layer)
            .ok_or("Every metal and cut must have a distinct material model")?;
        let range = mat.valid_min_c..=mat.valid_max_c;
        let correction = |c| 1. + mat.alpha_per_c * (c - self.reference_c);
        if mat.material.trim().is_empty()
            || mat.material.len() > 128
            || mat.valid_min_c <= -273.15
            || !range.contains(&self.reference_c)
            || !range.contains(&self.operating_c)
            || !finite(correction(mat.valid_min_c))
            || !finite(correction(mat.valid_max_c))
            || !finite(*resistance)
        {
            return Err("Material, temperature range or resistance correction is invalid".into());
        }
        let reference = *resistance;
        *resistance *= correction(self.operating_c);
        Ok(
            json!({"layer":layer,"material":mat.material,"alpha_per_c":mat.alpha_per_c,
            "reference_ohm":reference,"effective_ohm":*resistance}),
        )
    }
}

/// V1 is intentionally ideal. V2 derives each cell current and every source
/// coordinate exactly once and retains the detailed contact model for solving.
pub(super) fn resolve(m: &mut Model) -> Result<Option<Value>> {
    let Some(op) = &m.operating_point else {
        return if m.schema == "siliconforge.power-profile.v1" {
            Ok(None)
        } else {
            Err("Unknown profile or missing operating point".into())
        };
    };
    if m.schema != "siliconforge.power-profile.v2"
        || !m.current_ua.is_empty()
        || !m.sources_dbu.is_empty()
        || op.contacts.len() != 2
        || !finite(op.frequency_mhz)
        || op.dc_limits_c != op.operating_c
        || !finite(m.nominal_v)
    {
        return Err("V2 needs contacts, activity and limits at operating temperature".into());
    }
    let mut ids = BTreeSet::new();
    // Even perfectly conducting die metal cannot remove this package loss.
    let mut series_floor_ohm = 0.;
    for (net, pads) in &op.contacts {
        let mut locations = BTreeSet::new();
        if pads.is_empty() || pads.len() > 4096 {
            return Err("One to 4096 contacts required per rail".into());
        }
        for p in pads {
            if p.id.trim().is_empty()
                || p.id.len() > 128
                || !ids.insert(&p.id)
                || !locations.insert((p.layer, p.xy_dbu))
                || !(p.layer == m.metal[2].layer || p.layer == m.metal[3].layer)
                || !nonnegative(p.contact_ohm)
                || !nonnegative(p.package_ohm)
                || !finite(p.contact_ohm + p.package_ohm)
                || !finite(p.max_dc_ma)
            {
                return Err(
                    "Invalid or duplicate supply contact, layer, resistance or limit".into(),
                );
            }
        }
        m.sources_dbu
            .insert(net.clone(), pads.iter().map(|p| p.xy_dbu).collect());
        series_floor_ohm += 1.
            / pads
                .iter()
                .map(|p| 1. / (p.contact_ohm + p.package_ohm))
                .sum::<f64>();
    }
    let mut metals = vec![];
    let mut vias = vec![];
    for metal in &mut m.metal {
        metals.push(op.scale(metal.layer, &mut metal.sheet_ohm)?);
    }
    for via in &mut m.via {
        vias.push(op.scale(via.layer, &mut via.ohm)?);
    }
    let (mut leakage, mut internal, mut switched) = (0., 0., 0.);
    for (name, act) in &op.activity {
        if ![
            act.leakage_ua,
            act.internal_ua,
            act.load_ff,
            act.rises_per_cycle,
        ]
        .into_iter()
        .all(nonnegative)
        {
            return Err("Invalid activity, capacitance or current".into());
        }
        // Count positive transitions; 1 fF * 1 V * 1 MHz = 1 nA.
        let ac = act.load_ff * m.nominal_v * op.frequency_mhz * act.rises_per_cycle * 1e-3;
        m.current_ua
            .insert(name.clone(), act.leakage_ua + act.internal_ua + ac);
        switched += ac;
        leakage += act.leakage_ua;
        internal += act.internal_ua;
    }
    Ok(Some(
        json!({"frequency_mhz":op.frequency_mhz, "reference_c":op.reference_c,
        "operating_c":op.operating_c,"dc_limits_c":op.dc_limits_c,
        "ideal_die_min_drop_mv":series_floor_ohm*m.current_ua.values().sum::<f64>()*1e-3,
        "metal_per_square":metals,"via_per_cut":vias,"activity_instances":op.activity.len(),
        "leakage_ma":leakage*1e-3,"internal_ma":internal*1e-3,"switched_ma":switched*1e-3}),
    ))
}
