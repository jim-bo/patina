//! Immune cells from RNA.

use patina_cohort::cells::{Expression, marker_scores, shares};

/// Four made-up cell types over 30 genes, and a mixture of the first three
/// with noise.
const SIGNATURE: &str = "\
gene,a,b,c,d
g0,7.7,4.1,14.9,33.3
g1,78.5,22.9,10.3,7.8
g2,49.3,142.8,27.9,4.6
g3,6.4,137.0,25.6,2.5
g4,18.2,5.0,9.4,11.2
g5,8.5,39.0,18.6,9.9
g6,32.8,54.4,2.8,14.8
g7,6.2,16.3,4.3,20.6
g8,19.2,13.9,5.7,12.5
g9,5.4,4.0,26.3,5.3
g10,81.8,47.5,1.8,27.8
g11,5.4,20.9,21.2,1.8
g12,15.2,14.8,63.7,4.9
g13,48.7,5.4,13.5,7.3
g14,114.3,39.7,371.7,43.4
g15,55.4,55.1,9.7,18.5
g16,101.5,12.5,25.2,19.6
g17,41.7,13.0,16.7,26.9
g18,22.7,7.1,58.8,4.2
g19,4.8,4.3,64.1,13.0
g20,6.3,5.1,33.3,5.7
g21,4.4,42.0,4.8,13.6
g22,19.9,11.8,18.8,100.1
g23,10.8,4.4,2.2,15.7
g24,13.2,27.6,11.5,11.3
g25,8.5,10.8,24.3,12.7
g26,22.7,196.6,35.7,3.0
g27,160.8,30.5,6.5,59.6
g28,20.5,9.6,9.4,6.1
g29,21.3,72.4,13.6,33.3
";
const MIXTURE: &str = "\
gene,one
g0,12.9
g1,35.6
g2,77.9
g3,45.8
g4,9.6
g5,15.2
g6,33.2
g7,9.9
g8,13.1
g9,9.3
g10,66.5
g11,14.2
g12,30.8
g13,32.2
g14,162.0
g15,72.9
g16,69.6
g17,29.0
g18,30.1
g19,13.1
g20,10.4
g21,19.2
g22,20.2
g23,10.5
g24,17.2
g25,8.6
g26,126.1
g27,119.4
g28,11.5
g29,49.5
";

#[test]
fn shares_are_those_of_libsvm() {
    let mixture = Expression::parse(MIXTURE).unwrap();
    let found = shares(&mixture, &Expression::parse(SIGNATURE).unwrap()).unwrap();
    assert_eq!(found.names, ["a", "b", "c", "d"]);
    // scikit-learn's NuSVR with the best of ν 0.25, 0.5 and 0.75.
    for (cell, expected) in [0.520606, 0.261867, 0.175360, 0.042166]
        .into_iter()
        .enumerate()
    {
        let got: f64 = found.values[cell][0];
        assert!(
            (got - expected).abs() < 1e-4,
            "{cell}: {got}, not {expected}"
        );
    }
}

#[test]
fn a_signature_of_other_genes_is_refused() {
    let mixture = Expression::parse("gene,one\nx,1\ny,2\n").unwrap();
    let e = shares(&mixture, &Expression::parse(SIGNATURE).unwrap()).unwrap_err();
    assert!(e.contains("only 0 of the signature's 30 genes"), "{e}");
}

#[test]
fn marker_scores_are_the_mean_log_of_the_genes_there_are() {
    // As R writes it: no name over the genes, NA for not detected.
    let rna = Expression::parse("P1\tP2\nCD8A\t3\tNA\nCD8B\t15\t1\nFOXP3\t0\t7\n").unwrap();
    assert_eq!(rna.patients, ["P1", "P2"]);
    let scores = marker_scores(&rna);
    assert_eq!(scores.names, ["Regulatory T cells", "CD8 T cells"]);
    assert_eq!(scores.values, [[0.0, 3.0], [3.0, 0.5]]);
}
