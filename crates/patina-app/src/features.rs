//! Measure features: the size, shape, attenuation and texture of a structure
//! outlined on the CT series open (`patina-radiomics`). These are its
//! commands, and the numbers as they are kept and listed; the work is in
//! `viewer/features.rs`.

use std::collections::BTreeMap;
use std::path::Path;

use patina_api::{Command, Extension, Menu, Registry, Value, json};
use patina_radiology::Series;
use serde::{Deserialize, Serialize};

use crate::series_outlines::Outlines;

pub struct FeatureCommands;

fn command(
    id: &'static str,
    op: &'static str,
    label: &'static str,
    params: Value,
    description: &'static str,
) -> Command {
    let params = json!({ "type": "object", "properties": params });
    Command::with_args(id, label, Menu::Analyze, params, move |v, args| {
        v.series_op(op, args)
    })
    .describe(description)
}

impl Extension for FeatureCommands {
    fn name(&self) -> &'static str {
        "features"
    }

    fn register(&self, r: &mut Registry) {
        r.add(command(
            "features.dialog",
            "features-dialog",
            "Measure features…",
            json!({}),
            "Open the dialog that measures a structure outlined on the CT series open.",
        ));
        r.add(
            command(
                "features.measure",
                "features-measure",
                "Measure features",
                json!({
                    "structures": { "type": "array", "items": { "type": "string" }, "description":
                        "The structures to measure, by the names the outlines give them, such as Liver" },
                    "source": { "type": "string", "description":
                        "Which outlines, where a structure is in several: their source, from the \
                         outlines of the open series in app_state" },
                    "settings": { "type": "string", "enum": ["ct", "lung-ct"], "description":
                        "ct (the default) for any structure; lung-ct adds the filters of a \
                         published lung tumour study, slower" }
                }),
                "Measure structures outlined on the CT series open: size, shape, attenuation (HU) and \
                 texture by the IBSI definitions. Works on outlines of any kind: Patina's anatomy, \
                 those stored with the scan and published ones. It runs in the background: ask \
                 features.status, then read features.list. The numbers are kept with the scan, and \
                 edit.undo takes them back. For research: do not call a value normal or abnormal, \
                 and say when nobody has checked the outline.",
            )
            .hidden(),
        );
        r.add(
            command(
                "features.status",
                "features-status",
                "Measuring progress",
                json!({}),
                "How far features.measure is, or how the last run ended.",
            )
            .read_only()
            .hidden(),
        );
        r.add(
            command(
                "features.cancel",
                "features-cancel",
                "Cancel measuring features",
                json!({}),
                "Stop features.measure. Numbers from before stay as they were.",
            )
            .hidden(),
        );
        r.add(
            command(
                "features.list",
                "features-list",
                "Measured features",
                json!({}),
                "The features measured on the series open, by structure and with units, with who \
                 or what drew each outline and whether a person checked it.",
            )
            .read_only()
            .hidden(),
        );
        r.add(
            command(
                "features.export",
                "features-export",
                "Save features…",
                json!({ "path": { "type": "string", "description":
                    "Where to write the table (CSV). Without it, a file dialog opens." } }),
                "Write the features measured on the series open as CSV.",
            )
            .read_only(),
        );
        r.add(command(
            "features.remove",
            "features-remove",
            "Remove measured features",
            json!({}),
            "Remove the features measured on the series open. Undo brings them back.",
        ));
    }
}

/// One feature. The value is none where the outline doesn't define it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Number {
    pub name: String,
    pub value: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

/// What was measured of one structure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Of {
    pub structure: String,
    pub outlined_by: String,
    /// Whether a person checked the outline: "yes", "no" or "not stated".
    pub checked: String,
    pub settings: String,
    /// Slices in between that the outline leaves out.
    pub slices_skipped: usize,
    /// Patina's version.
    pub version: String,
    pub features: Vec<Number>,
}

/// The features kept for one series, as their file has them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Sheet {
    pub series: String,
    pub measured: Vec<Of>,
}

impl Sheet {
    /// Put `new` in place of what was measured of the same structures with
    /// the same settings.
    pub fn add(&mut self, new: Vec<Of>) {
        let same = |a: &Of, b: &Of| a.structure == b.structure && a.settings == b.settings;
        self.measured.retain(|m| !new.iter().any(|n| same(m, n)));
        self.measured.extend(new);
        self.measured
            .sort_by(|a, b| (&a.structure, &a.settings).cmp(&(&b.structure, &b.settings)));
    }

    /// One line for each number.
    pub fn csv(&self) -> String {
        let cell = |v: &str| match v.contains([',', '"', '\n']) {
            true => format!("\"{}\"", v.replace('"', "\"\"")),
            false => v.to_owned(),
        };
        let mut out = String::from(
            "series_instance_uid,structure,settings,outlined_by,outline_checked,slices_left_out,\
             feature,value,unit\n",
        );
        for m in &self.measured {
            for f in &m.features {
                let line = [
                    &*self.series,
                    &m.structure,
                    &m.settings,
                    &m.outlined_by,
                    &m.checked,
                    &m.slices_skipped.to_string(),
                    &f.name,
                    &f.value.map(|v| v.to_string()).unwrap_or_default(),
                    f.unit.as_deref().unwrap_or_default(),
                ];
                out += &(line.map(cell).join(",") + "\n");
            }
        }
        out
    }
}

/// The features kept for the series of the scan open.
#[derive(Default)]
pub struct Kept(BTreeMap<String, Sheet>);

impl Kept {
    /// Read a file again, or forget its series if it is gone.
    pub fn keep(&mut self, file: &Path) {
        let Some(uid) = file.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
            return;
        };
        self.0.remove(&uid);
        match read(file) {
            Ok(Some(s)) => drop(self.0.insert(uid, s)),
            Ok(None) => {}
            Err(e) => log::warn!("{e}"),
        }
    }

    pub fn on(&self, series: &Series) -> Option<&Sheet> {
        self.0.get(&series.series_instance_uid)
    }

    /// The main numbers of each structure under the list of outlines, and
    /// what to do next. Gives a command to run.
    pub fn ui(
        &self,
        ui: &mut egui::Ui,
        outlines: &Outlines,
        on: &Series,
    ) -> Option<(&'static str, Value)> {
        let mut asked = None;
        let sheet = self.on(on);
        let can = on.modality == "CT" && outlines.measurable(on).next().is_some();
        if sheet.is_none() && !can {
            return None;
        }
        ui.add_space(12.0);
        ui.heading("Features");
        for m in sheet.iter().flat_map(|s| &s.measured) {
            ui.add_space(4.0);
            ui.strong(match &*m.settings {
                "lung-ct" => format!("{}, with filters", m.structure),
                _ => m.structure.clone(),
            });
            ui.label(egui::RichText::new(m.about()).small());
            for (name, label) in MAIN {
                let f = m.features.iter().find(|f| f.name == name);
                if let Some(f) = f {
                    ui.horizontal(|ui| {
                        ui.label(label);
                        let right = egui::Layout::right_to_left(egui::Align::Center);
                        ui.with_layout(right, |ui| ui.weak(f.words()));
                    });
                }
            }
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let mut button = |words: &str, id: &'static str, hint: &str| {
                if ui.small_button(words).on_hover_text(hint).clicked() {
                    asked = Some((id, json!({})));
                }
            };
            if can {
                button(
                    "Measure features…",
                    "features.dialog",
                    "Measure the size, shape, attenuation and texture of an outlined structure",
                );
            }
            if sheet.is_some() {
                button(
                    "Save features…",
                    "features.export",
                    "Save every number as a table (CSV)",
                );
                button(
                    "Remove features",
                    "features.remove",
                    "Remove these numbers from the scan. Undo brings them back",
                );
            }
        });
        asked
    }
}

/// The features of a file; none if there is no file.
pub fn read(file: &Path) -> Result<Option<Sheet>, String> {
    let bytes = match std::fs::read(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        read => read.map_err(|e| format!("{}: {e}", file.display()))?,
    };
    let sheet = serde_json::from_slice(&bytes);
    sheet
        .map(Some)
        .map_err(|e| format!("{} can't be read: {e}", file.display()))
}

/// The features shown on screen. The others are in the table.
const MAIN: [(&str, &str); 4] = [
    ("shape_volume", "Volume"),
    ("shape_maximum_diameter", "Longest diameter"),
    ("intensity_mean", "Mean attenuation"),
    ("intensity_std", "Standard deviation"),
];

impl Of {
    /// Where the outline is from, and what to know about it.
    fn about(&self) -> String {
        let mut out = format!(
            "Outlined by: {}. Outline checked by a person: {}.",
            self.outlined_by, self.checked
        );
        if self.slices_skipped > 0 {
            out += &format!(
                " The outline leaves out {} slices in between, so the volume may be too small.",
                self.slices_skipped
            );
        }
        out
    }
}

impl Number {
    fn words(&self) -> String {
        let unit = self.unit.as_deref().unwrap_or_default();
        match self.value {
            None => "not defined".into(),
            Some(v) if self.name == "shape_volume" => format!("{:.1} mL", v / 1000.0),
            Some(v) if self.name.starts_with("shape") => format!("{v:.1} {unit}"),
            Some(v) => format!("{v:.0} {unit}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(structure: &str, settings: &str, value: f64) -> Of {
        Of {
            structure: structure.into(),
            outlined_by: "A program: one, two".into(),
            checked: "no".into(),
            settings: settings.into(),
            slices_skipped: 0,
            version: "0".into(),
            features: vec![Number {
                name: "intensity_mean".into(),
                value: Some(value),
                unit: Some("HU".into()),
            }],
        }
    }

    #[test]
    fn a_new_measurement_replaces_the_last_of_its_kind() {
        let mut s = Sheet {
            series: "1.2".into(),
            ..Sheet::default()
        };
        s.add(vec![of("Spleen", "ct", 1.0), of("Liver", "ct", 2.0)]);
        s.add(vec![of("Liver", "ct", 3.0), of("Liver", "lung-ct", 4.0)]);
        let all: Vec<_> = s
            .measured
            .iter()
            .map(|m| (&*m.structure, &*m.settings, m.features[0].value.unwrap()))
            .collect();
        assert_eq!(
            all,
            [
                ("Liver", "ct", 3.0),
                ("Liver", "lung-ct", 4.0),
                ("Spleen", "ct", 1.0)
            ]
        );
        let csv = s.csv();
        assert_eq!(csv.lines().count(), 4);
        assert!(csv.contains("1.2,Liver,ct,\"A program: one, two\",no,0,intensity_mean,3,HU"));
    }
}
