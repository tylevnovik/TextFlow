//! Bind descriptions to the actual ordered producers, not to row values or
//! the newest table with the same title. No extra data scans or JSON decoding.
use super::Plan;
use crate::{
    model::field,
    views::{Schema, inherited_ports},
};
use std::collections::HashMap;
use textflow_files::Sheet;

impl Plan {
    pub(in crate::native::pipeline) fn name_measures(&self, sheets: &mut [Sheet<'_>]) {
        let indexes = sheets
            .iter()
            .enumerate()
            .map(|(i, s)| (s.key, i))
            .collect::<HashMap<_, _>>();
        for node in self.ordered() {
            let kind = node.node_type.as_str();
            let cfg = &node.config;
            if kind == "table_input" {
                if let Some(source) = self.history_headers.get(field(cfg, "artifact_id")) {
                    for port in &node.outputs {
                        let key = self.result_key(node, &port.port_id);
                        if let Some(&idx) = indexes.get(key.as_str()) {
                            sheets[idx].measures = source.measures.clone();
                        }
                    }
                }
                continue;
            }
            let payload = kind == "result_gate" && self.producer_of(node, "payload_in").is_some();
            for port in &node.outputs {
                let Some((first, second)) = inherited_ports(kind, &port.port_id, payload) else {
                    continue;
                };
                let Some(&i) = indexes.get(self.result_key(node, &port.port_id).as_str()) else {
                    continue;
                };
                let lookup = |inlet: &str| -> Option<Schema> {
                    let (owner, port) = self.producer_of(node, inlet)?;
                    let &index = indexes.get(self.result_key(owner, port).as_str())?;
                    let sheet = &sheets[index];
                    Some(Schema {
                        columns: sheet.fields.clone(),
                        measures: sheet.measures.clone(),
                    })
                };
                let Some(left) = lookup(first) else {
                    continue;
                };
                let right = second.and_then(lookup).unwrap_or_default();
                let mut out = Schema {
                    columns: sheets[i].fields.clone(),
                    measures: sheets[i].measures.clone(),
                };
                out.derive(kind, cfg, &left, &right);
                sheets[i].measures = out.measures;
            }
        }
    }
}
