//! How much of each immune cell type a bulk RNA profile shows.

use std::collections::BTreeMap;

use patina_core::metadata_csv::{self, Csv};

use crate::study::Table;

/// Gene expression of many patients: for each gene a value for each patient,
/// on a linear scale such as FPKM or TPM. A gene not detected is 0.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Expression {
    pub patients: Vec<String>,
    pub genes: BTreeMap<String, Vec<f64>>,
}

impl Expression {
    /// Read a table with a gene in each row and a patient in each column.
    pub fn parse(text: &str) -> Result<Expression, String> {
        // R leaves out the name of the column that names the rows.
        let nameless = ["\t", ","].into_iter().find(|sep| {
            let mut counts = text.lines().map(|l| l.matches(sep).count());
            let head = counts.next().unwrap_or(0);
            head > 0 && counts.next() == Some(head + 1)
        });
        let Csv { headers, rows } = match nameless {
            Some(sep) => metadata_csv::parse(&format!("gene{sep}{text}"))?,
            None => metadata_csv::parse(text)?,
        };
        let patients: Vec<String> = headers.into_iter().skip(1).collect();
        let mut genes = BTreeMap::new();
        for row in rows {
            let Some((gene, values)) = row.split_first() else {
                continue;
            };
            let mut values: Vec<f64> = values
                .iter()
                .map(|v| {
                    v.parse()
                        .ok()
                        .filter(|v: &f64| v.is_finite())
                        .unwrap_or(0.0)
                })
                .collect();
            values.resize(patients.len(), 0.0);
            genes.entry(gene.clone()).or_insert(values);
        }
        if patients.is_empty() || genes.is_empty() {
            return Err("the expression table has no patients or no genes".to_owned());
        }
        Ok(Expression { patients, genes })
    }

    /// Where each of `patients` is in this table.
    pub fn find(&self, patient: &str) -> Option<usize> {
        self.patients.iter().position(|p| p == patient)
    }
}

/// Genes that mark one cell type each, from Table 1 of Danaher et al., "Gene
/// expression markers of Tumor Infiltrating Leukocytes", J Immunother Cancer
/// 2017;5:18, doi:10.1186/s40425-017-0215-8 (CC BY 4.0).
const MARKERS: [(&str, &str); 14] = [
    (
        "B cells",
        "BLK CD19 FCRL2 MS4A1 KIAA0125 TNFRSF17 TCL1A SPIB PNOC",
    ),
    ("CD45", "PTPRC"),
    (
        "Cytotoxic cells",
        "PRF1 GZMA GZMB NKG7 GZMH KLRK1 KLRB1 KLRD1 CTSW GNLY",
    ),
    ("Dendritic cells", "CCL13 CD209 HSD11B1"),
    ("Exhausted CD8 T cells", "LAG3 CD244 EOMES PTGER4"),
    ("Macrophages", "CD68 CD84 CD163 MS4A4A"),
    ("Mast cells", "TPSB2 TPSAB1 CPA3 MS4A2 HDC"),
    (
        "Neutrophils",
        "FPR1 SIGLEC5 CSF3R FCAR FCGR3B CEACAM3 S100A12",
    ),
    ("CD56dim NK cells", "KIR2DL3 KIR3DL1 KIR3DL2 IL21R"),
    ("NK cells", "XCL1 XCL2 NCR1"),
    ("T cells", "CD6 CD3D CD3E SH2D1A TRAT1 CD3G"),
    ("Th1 cells", "TBX21"),
    ("Regulatory T cells", "FOXP3"),
    ("CD8 T cells", "CD8A CD8B"),
];

/// A score for each cell type and patient: the mean of log2(1 + expression)
/// over the type's marker genes. Scores compare patients, not cell types. A
/// type none of whose genes was measured is left out.
pub fn marker_scores(rna: &Expression) -> Table {
    let mut out = Table::default();
    for (cell, genes) in MARKERS {
        let found: Vec<&Vec<f64>> = genes.split(' ').filter_map(|g| rna.genes.get(g)).collect();
        if found.is_empty() {
            continue;
        }
        let score = |p: usize| {
            let sum: f64 = found.iter().map(|g| (1.0 + g[p]).log2()).sum();
            sum / found.len() as f64
        };
        out.names.push(cell.to_owned());
        out.values
            .push((0..rna.patients.len()).map(score).collect());
    }
    out
}

/// The share of each cell type of `signature` in every patient's immune
/// cells, by the regression CIBERSORT uses (Newman et al., Nat Methods 2015,
/// doi:10.1038/nmeth.3337), without its quantile normalisation, which is
/// not meant for RNA sequencing. `signature` has a gene in each row and a
/// cell type in each column.
pub fn shares(rna: &Expression, signature: &Expression) -> Result<Table, String> {
    let (mut reference, mut mixed) = (Vec::new(), Vec::new());
    for (gene, row) in &signature.genes {
        if let Some(m) = rna.genes.get(gene) {
            reference.push(row.clone());
            mixed.push(m);
        }
    }
    if reference.len() < 2 * signature.patients.len() {
        return Err(format!(
            "only {} of the signature's {} genes were measured",
            reference.len(),
            signature.genes.len()
        ));
    }
    let all: Vec<f64> = reference.iter().flatten().copied().collect();
    let (mean, sd) = spread(&all);
    for v in reference.iter_mut().flatten() {
        *v = (*v - mean) / sd;
    }
    let mut out = Table {
        names: signature.patients.clone(),
        values: vec![vec![f64::NAN; rna.patients.len()]; signature.patients.len()],
    };
    let best = |p: usize| -> Option<Vec<f64>> {
        let y: Vec<f64> = mixed.iter().map(|m| m[p]).collect();
        let (mean, sd) = spread(&y);
        if sd == 0.0 {
            return None;
        }
        let y: Vec<f64> = y.iter().map(|v| (v - mean) / sd).collect();
        let fits = [0.25, 0.5, 0.75].map(|nu| fit(&reference, &y, nu));
        let best = fits.into_iter().min_by(|a, b| a.0.total_cmp(&b.0));
        best.map(|f| f.1)
    };
    for p in 0..rna.patients.len() {
        for (of_cell, share) in out.values.iter_mut().zip(best(p).into_iter().flatten()) {
            of_cell[p] = share;
        }
    }
    Ok(out)
}

/// The shares one regression gives, and how far they are from `y`.
fn fit(reference: &[Vec<f64>], y: &[f64], nu: f64) -> (f64, Vec<f64>) {
    let mut w = support(reference, y, nu);
    w.iter_mut().for_each(|w| *w = w.max(0.0));
    let sum: f64 = w.iter().sum();
    w.iter_mut().for_each(|w| *w /= sum);
    let off = reference
        .iter()
        .zip(y)
        .map(|(r, y)| (dot(r, &w) - y).powi(2));
    ((off.sum::<f64>() / y.len() as f64).sqrt(), w)
}

/// The weights of a linear ν-support vector regression with cost 1.
///
/// Its dual gives each gene a pull up and a pull down, from 0 to 1, with the
/// sum of each side fixed: a quadratic programme, solved by an interior-point
/// method. The kernel has only as many dimensions as there are cell types, so
/// each step solves a small system and a few dozen steps are enough.
fn support(reference: &[Vec<f64>], y: &[f64], nu: f64) -> Vec<f64> {
    const CLOSE: f64 = 1e-9;
    let (n, cells) = (y.len(), reference[0].len());
    let size = cells + 2;
    let sign = |i: usize| if i < n { 1.0 } else { -1.0 };
    // The pulls, and what holds each above 0 and below 1.
    let mut pull = vec![nu / 2.0; 2 * n];
    let (mut low, mut high) = (vec![1.0; 2 * n], vec![1.0; 2 * n]);
    let mut level = [0.0; 2];
    let mut w = vec![0.0; cells];
    for _ in 0..200 {
        let gap: f64 = (0..2 * n)
            .map(|i| pull[i] * low[i] + (1.0 - pull[i]) * high[i])
            .sum::<f64>()
            / (4 * n) as f64;
        let aim = 0.1 * gap;
        // Solve for the change of the weights and of the two levels.
        let mut system = vec![vec![0.0; size + 1]; size];
        for (c, row) in system.iter_mut().enumerate().take(cells) {
            row[c] = 1.0;
        }
        let (mut off, mut soft) = (vec![0.0; 2 * n], vec![0.0; 2 * n]);
        let mut worst = 0.0_f64;
        for i in 0..2 * n {
            let (row, side) = (&reference[i % n], i / n);
            let slope = sign(i) * (dot(row, &w) - y[i % n]) - level[side];
            worst = worst.max((slope - low[i] + high[i]).abs());
            off[i] = aim / pull[i] - aim / (1.0 - pull[i]) - slope;
            soft[i] = 1.0 / (low[i] / pull[i] + high[i] / (1.0 - pull[i]));
            for a in 0..cells {
                let va = sign(i) * row[a] * soft[i];
                for b in 0..cells {
                    system[a][b] += va * sign(i) * row[b];
                }
                system[a][cells + side] -= va;
                system[cells + side][a] -= va;
                system[a][size] += va * off[i];
            }
            system[cells + side][cells + side] += soft[i];
            system[cells + side][size] -= soft[i] * off[i];
        }
        if gap < CLOSE && worst < CLOSE {
            break;
        }
        let Some(change) = solve(system) else { break };
        // As far as every pull and hold stays positive.
        let (mut by, mut step) = (vec![0.0; 2 * n], 1.0_f64);
        let (mut by_low, mut by_high) = (vec![0.0; 2 * n], vec![0.0; 2 * n]);
        for i in 0..2 * n {
            let toward = sign(i) * dot(&reference[i % n], &change[..cells]);
            by[i] = soft[i] * (off[i] + change[cells + i / n] - toward);
            by_low[i] = (aim - low[i] * by[i]) / pull[i] - low[i];
            by_high[i] = (aim + high[i] * by[i]) / (1.0 - pull[i]) - high[i];
            for (at, by) in [
                (pull[i], by[i]),
                (1.0 - pull[i], -by[i]),
                (low[i], by_low[i]),
                (high[i], by_high[i]),
            ] {
                if by < 0.0 {
                    step = step.min(-0.99 * at / by);
                }
            }
        }
        for i in 0..2 * n {
            pull[i] += step * by[i];
            low[i] += step * by_low[i];
            high[i] += step * by_high[i];
        }
        for (w, by) in w.iter_mut().zip(&change) {
            *w += step * by;
        }
        for (level, by) in level.iter_mut().zip(&change[cells..]) {
            *level += step * by;
        }
    }
    w
}

/// Solve a linear system, each row ending with its right-hand side.
fn solve(mut rows: Vec<Vec<f64>>) -> Option<Vec<f64>> {
    let n = rows.len();
    for c in 0..n {
        let best = (c..n).max_by(|a, b| rows[*a][c].abs().total_cmp(&rows[*b][c].abs()))?;
        rows.swap(c, best);
        let (done, rest) = rows.split_at_mut(c + 1);
        let lead = &done[c];
        if lead[c] == 0.0 || !lead[c].is_finite() {
            return None;
        }
        for row in rest {
            let times = row[c] / lead[c];
            for (x, l) in row.iter_mut().zip(lead).skip(c) {
                *x -= times * l;
            }
        }
    }
    let mut out = vec![0.0; n];
    for r in (0..n).rev() {
        out[r] = (rows[r][n] - dot(&rows[r][r + 1..n], &out[r + 1..])) / rows[r][r];
    }
    Some(out)
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// The mean and the standard deviation.
fn spread(v: &[f64]) -> (f64, f64) {
    let n = v.len() as f64;
    let mean = v.iter().sum::<f64>() / n;
    let var = v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.0);
    (mean, var.sqrt())
}
