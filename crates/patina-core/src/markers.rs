//! Channel names of cyclic multiplex images (CyCIF, CODEX/PhenoCycler,
//! Orion, IMC).
//!
//! Cyclic methods stain, image and bleach several rounds, so one image has
//! a nuclear channel per cycle (`DNA_1` … `DNA_10`), autofluorescence or
//! background channels, and the markers of each cycle. Files name them in
//! many ways; MCMICRO keeps the truth in a `markers.csv` beside the image.
//! This module reads both:
//!
//! * [`parse_name`] finds the cycle and marker in a channel name
//!   (`Cycle 2: CD3`, `cyc002_ch003_CD3`, `c2-CD3`, `CD3 (cycle 2)`,
//!   `DNA_3`, `R4_PanCK`).
//! * [`parse_markers_csv`] reads MCMICRO's `markers.csv` (`channel_number`,
//!   `cycle_number`, `marker_name`, `background`, `remove`, …) or a plain
//!   list of names, one per line.
//! * [`nuclear_channel`] picks the nuclear channel to segment on: the first
//!   cycle's DAPI, Hoechst or DNA.

use serde::Serialize;

use crate::multiplex::parse_csv;

/// What a channel name says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChannelLabel {
    /// The marker (or stain) without the cycle part.
    pub marker: String,
    /// Imaging cycle (round), from 1, when the name gives one.
    pub cycle: Option<u32>,
    /// DAPI, Hoechst, DNA or another nuclear stain.
    pub nuclear: bool,
    /// Background, autofluorescence or blank channel.
    pub background: bool,
}

const NUCLEAR: [&str; 8] = [
    "dapi",
    "hoechst",
    "dna",
    "nucle",
    "h3342",
    "draq",
    "sytox",
    "hematoxylin",
];
const BACKGROUND: [&str; 5] = ["background", "autofluor", "blank", "empty", "_bg"];

/// Whether a marker name is a nuclear stain.
pub fn is_nuclear(marker: &str) -> bool {
    let m = marker.to_ascii_lowercase();
    NUCLEAR
        .iter()
        .any(|n| m.starts_with(n) || m.contains(&format!("_{n}")))
        || m == "dna"
}

fn is_background(marker: &str) -> bool {
    let m = marker.to_ascii_lowercase();
    BACKGROUND.iter().any(|b| m.contains(b))
        || (m.len() > 2 && m.starts_with("af") && m[2..].chars().all(|c| c.is_ascii_digit()))
}

/// Leading digits of `s`, and the rest.
fn digits(s: &str) -> Option<(u32, &str)> {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    if end == 0 {
        return None;
    }
    Some((s[..end].parse().ok()?, &s[end..]))
}

fn trim_sep(s: &str) -> &str {
    s.trim_matches(|c: char| c == '_' || c == '-' || c == ':' || c == ' ' || c == '.')
}

/// Find the cycle and marker in a channel name.
pub fn parse_name(name: &str) -> ChannelLabel {
    let n = name.trim();
    let lower = n.to_ascii_lowercase();
    let mut cycle = None;
    let mut marker = n.to_owned();

    // Prefixes: "Cycle 2: CD3", "cycle02_CD3", "cyc002_ch003_CD3",
    // "Round 3 CD3", "R3_CD3", "c2-CD3".
    for p in ["cycle", "cyc", "round", "r", "c"] {
        if lower.starts_with(p) {
            let rest_orig = &n[p.len()..];
            let r = rest_orig.trim_start_matches([' ', '_', '-']);
            let skipped = rest_orig.len() - r.len();
            if let Some((k, after)) = digits(r) {
                // "c2" must be followed by a separator, so "CD3" is not cycle 2.
                let sep_ok = after.is_empty()
                    || after.starts_with(['_', '-', ':', ' ', '.'])
                    || p.len() > 1 && skipped > 0;
                if sep_ok && !after.is_empty() {
                    let mut m = trim_sep(after);
                    // CODEX: "cyc002_reg001_ch003_CD3" or "cyc2_ch3_CD3".
                    for q in ["reg", "ch"] {
                        let ml = m.to_ascii_lowercase();
                        if let Some(r2) = ml.strip_prefix(q)
                            && let Some((_, after2)) = digits(r2)
                            && after2.starts_with(['_', '-', ':', ' '])
                        {
                            m = trim_sep(&m[m.len() - after2.len()..]);
                        }
                    }
                    if !m.is_empty() {
                        cycle = Some(k);
                        marker = m.to_owned();
                    }
                    break;
                }
            }
        }
    }
    // Suffixes: "CD3 (cycle 2)", "CD3 [c2]", "CD3_cycle2".
    if cycle.is_none() {
        let l = marker.to_ascii_lowercase();
        for p in [
            "(cycle", "[cycle", "(c", "[c", "_cycle", " cycle", "(round", "_round",
        ] {
            if let Some(at) = l.rfind(p) {
                let tail = &marker[at + p.len()..];
                let t = tail.trim_start_matches([' ', '_', '-']);
                if let Some((k, rest)) = digits(t)
                    && trim_sep(rest.trim_end_matches([')', ']'])).is_empty()
                {
                    cycle = Some(k);
                    marker = trim_sep(&marker[..at]).to_owned();
                    break;
                }
            }
        }
    }
    // MCMICRO: "DNA_3", "DAPI_2", "Hoechst-1".
    if cycle.is_none()
        && let Some(i) = marker.rfind(['_', '-', ' '])
        && is_nuclear(&marker[..i])
        && let Some((k, rest)) = digits(&marker[i + 1..])
        && rest.is_empty()
    {
        cycle = Some(k);
        marker = marker[..i].to_owned();
    }
    ChannelLabel {
        nuclear: is_nuclear(&marker),
        background: is_background(&marker),
        marker,
        cycle,
    }
}

/// One row of a `markers.csv`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MarkerRow {
    /// Channel index in the image, from 0.
    pub channel: usize,
    pub marker: String,
    pub cycle: Option<u32>,
    /// MCMICRO's `remove` column: exclude from analysis.
    pub remove: bool,
    /// The background channel to subtract, by marker name.
    pub background: Option<String>,
    pub excitation_nm: Option<f64>,
    pub emission_nm: Option<f64>,
}

/// Read MCMICRO's `markers.csv`, or a plain list of names (one per line,
/// or one comma-separated line). Rows are returned in channel order.
pub fn parse_markers_csv(text: &str) -> Result<Vec<MarkerRow>, String> {
    let rows = parse_csv(text);
    let Some(head) = rows.first() else {
        return Err("the markers file is empty".into());
    };
    let lower: Vec<String> = head.iter().map(|h| h.trim().to_ascii_lowercase()).collect();
    let col = |names: &[&str]| lower.iter().position(|h| names.contains(&h.as_str()));
    let Some(name_col) = col(&["marker_name", "marker", "name", "channel_name", "target"]) else {
        // A plain list of names.
        let names: Vec<String> = if rows.len() == 1 {
            rows[0].iter().map(|s| s.trim().to_owned()).collect()
        } else {
            rows.iter()
                .filter_map(|r| r.first().map(|s| s.trim().to_owned()))
                .collect()
        };
        return Ok(names
            .into_iter()
            .filter(|n| !n.is_empty())
            .enumerate()
            .map(|(i, n)| {
                let l = parse_name(&n);
                MarkerRow {
                    channel: i,
                    cycle: l.cycle,
                    marker: n,
                    remove: false,
                    background: None,
                    excitation_nm: None,
                    emission_nm: None,
                }
            })
            .collect());
    };
    let ch = col(&["channel_number", "channel", "channel_index"]);
    let cyc = col(&["cycle_number", "cycle", "round"]);
    let remove = col(&["remove", "exclude"]);
    let bg = col(&["background"]);
    let ex = col(&["excitation_wavelength", "excitation"]);
    let em = col(&["emission_wavelength", "emission"]);
    let get = |r: &Vec<String>, c: Option<usize>| {
        c.and_then(|c| r.get(c))
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    };
    // channel_number counts from 1 in MCMICRO; accept 0-based files too.
    let numbers: Vec<Option<usize>> = rows[1..]
        .iter()
        .map(|r| get(r, ch).and_then(|s| s.parse().ok()))
        .collect();
    let base = if numbers.iter().flatten().any(|&n| n == 0) {
        0
    } else {
        1
    };
    let mut out: Vec<MarkerRow> = rows[1..]
        .iter()
        .enumerate()
        .filter_map(|(i, r)| {
            let marker = get(r, Some(name_col))?;
            Some(MarkerRow {
                channel: numbers[i].map_or(i, |n| n.saturating_sub(base)),
                cycle: get(r, cyc)
                    .and_then(|s| s.parse().ok())
                    .or_else(|| parse_name(&marker).cycle),
                remove: get(r, remove).is_some_and(|s| {
                    matches!(s.to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "x")
                }),
                background: get(r, bg),
                excitation_nm: get(r, ex).and_then(|s| s.parse().ok()),
                emission_nm: get(r, em).and_then(|s| s.parse().ok()),
                marker,
            })
        })
        .collect();
    out.sort_by_key(|r| r.channel);
    Ok(out)
}

/// The channel names a `markers.csv` gives an image with `count` channels.
/// Errors when the file does not cover every channel exactly once.
pub fn names_for(rows: &[MarkerRow], count: usize) -> Result<Vec<String>, String> {
    let mut names = vec![None; count];
    for r in rows {
        let slot = names.get_mut(r.channel).ok_or_else(|| {
            format!(
                "the markers file names channel {} but the image has {count}",
                r.channel + 1
            )
        })?;
        if slot.is_some() {
            return Err(format!("channel {} is named twice", r.channel + 1));
        }
        *slot = Some(r.marker.clone());
    }
    names
        .into_iter()
        .enumerate()
        .map(|(i, n)| n.ok_or_else(|| format!("the markers file does not name channel {}", i + 1)))
        .collect()
}

/// The rows of one cycle, renumbered from channel 0: for a file that holds
/// a single cycle of a multi-cycle `markers.csv` (MCMICRO's raw cycles).
pub fn cycle_rows(rows: &[MarkerRow], cycle: u32) -> Vec<MarkerRow> {
    let mut out: Vec<MarkerRow> = rows
        .iter()
        .filter(|r| r.cycle == Some(cycle))
        .cloned()
        .collect();
    out.sort_by_key(|r| r.channel);
    for (i, r) in out.iter_mut().enumerate() {
        r.channel = i;
    }
    out
}

/// The marker part of a measurement name: `CD3e` in `Cell: CD3e mean`.
fn measured(column: &str) -> Option<&str> {
    let (_, rest) = column.split_once(": ")?;
    Some(rest.rsplit_once(' ')?.0)
}

/// The measurements of the channel called `name`: the columns that name it,
/// or, when none does, those of the same marker under another spelling
/// (`Cell: CD3e mean` for `CD3`; a publisher's cell table often spells its
/// markers another way than the image). Two spellings at once are left
/// alone: nothing says which is meant.
pub fn measurements_of<'a>(columns: &'a [String], name: &str) -> Vec<&'a String> {
    let needle = format!(": {name} ");
    let own: Vec<&String> = columns.iter().filter(|c| c.contains(&needle)).collect();
    if !own.is_empty() {
        return own;
    }
    let Some(id) = crate::mapping::marker_id(name) else {
        return own;
    };
    let same: Vec<&String> = columns
        .iter()
        .filter(|c| measured(c).and_then(crate::mapping::marker_id) == Some(id))
        .collect();
    let mut names: Vec<&str> = same.iter().filter_map(|c| measured(c)).collect();
    names.sort_unstable();
    names.dedup();
    if names.len() == 1 { same } else { own }
}

/// The nuclear channel to segment on: the earliest cycle's DAPI, Hoechst or
/// DNA channel (the first cycle has the least tissue loss), else 0.
pub fn nuclear_channel(names: &[String]) -> usize {
    named_nuclear_channel(names).unwrap_or(0)
}

/// The same, `None` when no name says it is a nuclear stain.
pub fn named_nuclear_channel(names: &[String]) -> Option<usize> {
    names
        .iter()
        .enumerate()
        .map(|(i, n)| (i, parse_name(n)))
        .filter(|(_, l)| l.nuclear && !l.background)
        .min_by_key(|(i, l)| (l.cycle.unwrap_or(0), *i))
        .map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(n: &str) -> (String, Option<u32>) {
        let l = parse_name(n);
        (l.marker, l.cycle)
    }

    #[test]
    fn cycle_names_in_common_styles() {
        assert_eq!(p("Cycle 2: CD3"), ("CD3".into(), Some(2)));
        assert_eq!(p("cycle02_CD8a"), ("CD8a".into(), Some(2)));
        assert_eq!(p("cyc002_reg001_ch003_CD45"), ("CD45".into(), Some(2)));
        assert_eq!(p("cyc3_ch2_PanCK"), ("PanCK".into(), Some(3)));
        assert_eq!(p("R4_PD-L1"), ("PD-L1".into(), Some(4)));
        assert_eq!(p("Round 5 FOXP3"), ("FOXP3".into(), Some(5)));
        assert_eq!(p("c2-CD20"), ("CD20".into(), Some(2)));
        assert_eq!(p("CD3 (cycle 7)"), ("CD3".into(), Some(7)));
        assert_eq!(p("CD4 [c9]"), ("CD4".into(), Some(9)));
        assert_eq!(p("DNA_3"), ("DNA".into(), Some(3)));
        assert_eq!(p("DAPI-1"), ("DAPI".into(), Some(1)));
        // Names that only look like cycles.
        assert_eq!(p("CD3"), ("CD3".into(), None));
        assert_eq!(p("CD45RO"), ("CD45RO".into(), None));
        assert_eq!(p("Ki-67"), ("Ki-67".into(), None));
        assert_eq!(p("CD8A_2"), ("CD8A_2".into(), None));
        assert_eq!(p("Cy5"), ("Cy5".into(), None));
        assert_eq!(p("Collagen"), ("Collagen".into(), None));
        assert_eq!(p("Rabbit IgG"), ("Rabbit IgG".into(), None));
        assert!(parse_name("Hoechst").nuclear);
        assert!(parse_name("A488_background").background);
        assert!(parse_name("AF488").background);
        assert!(!parse_name("CD8a").nuclear);
    }

    const MCMICRO: &str = "channel_number,cycle_number,marker_name,Filter,excitation_wavelength,emission_wavelength,background,exposure,remove
1,1,DNA_1,DAPI,395,431,,100,
2,1,AF488,FITC,485,525,,100,TRUE
3,1,AF555,Sytox,555,590,,100,TRUE
4,1,AF647,Cy5,640,690,,100,TRUE
5,2,DNA_2,DAPI,395,431,,100,
6,2,A488_background,FITC,485,525,AF488,100,
7,2,A555_background,Sytox,555,590,AF555,100,
8,2,A647_background,Cy5,640,690,AF647,100,
9,3,DNA_3,DAPI,395,431,,100,
10,3,FDX1,FITC,485,525,AF488,100,
11,3,CD357,Sytox,555,590,AF555,100,
12,3,CD1D,Cy5,640,690,AF647,100,
";

    #[test]
    fn reads_mcmicro_markers_csv() {
        let rows = parse_markers_csv(MCMICRO).unwrap();
        assert_eq!(rows.len(), 12);
        assert_eq!(rows[0].marker, "DNA_1");
        assert_eq!(rows[0].channel, 0);
        assert_eq!(rows[10].cycle, Some(3));
        assert!(rows[1].remove && !rows[4].remove);
        assert_eq!(rows[9].background.as_deref(), Some("AF488"));
        assert_eq!(rows[9].emission_nm, Some(525.0));
        let names = names_for(&rows, 12).unwrap();
        assert_eq!(names[11], "CD1D");
        assert!(names_for(&rows, 10).is_err());
        assert!(names_for(&rows[1..], 12).unwrap_err().contains("channel 1"));
        assert_eq!(nuclear_channel(&names), 0);
        let c3 = cycle_rows(&rows, 3);
        assert_eq!(
            names_for(&c3, 4).unwrap(),
            ["DNA_3", "FDX1", "CD357", "CD1D"]
        );
        assert!(cycle_rows(&rows, 9).is_empty());
    }

    #[test]
    fn reads_plain_name_lists() {
        let rows = parse_markers_csv("Hoechst\nCD45\nCD8a\n").unwrap();
        assert_eq!(names_for(&rows, 3).unwrap(), ["Hoechst", "CD45", "CD8a"]);
        let rows = parse_markers_csv("DAPI,CD3,CD8").unwrap();
        assert_eq!(rows.len(), 3);
        assert!(parse_markers_csv("").is_err());
    }

    #[test]
    fn nuclear_channel_prefers_the_first_cycle() {
        let names: Vec<String> = ["CD3", "DNA_2", "DNA_1", "CD8"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(nuclear_channel(&names), 2);
        let names: Vec<String> = ["CD3", "Hoechst"].iter().map(|s| s.to_string()).collect();
        assert_eq!(nuclear_channel(&names), 1);
        assert_eq!(nuclear_channel(&["x".to_string()]), 0);
        // Registration used to keep its own list with DRAQ7 in it.
        let names: Vec<String> = ["CD3", "DRAQ7"].iter().map(|s| s.to_string()).collect();
        assert_eq!(nuclear_channel(&names), 1);
    }
}
