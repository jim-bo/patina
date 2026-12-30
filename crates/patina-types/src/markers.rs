//! Parsing multiplex channel names and picking the nuclear channel.

use serde::Serialize;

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
