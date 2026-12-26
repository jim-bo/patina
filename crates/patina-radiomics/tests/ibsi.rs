//! The features against IBSI's reference values.
//!
//! The digital phantom (80 voxels, by Alex Zwanenburg, CC BY 4.0) is in the
//! code. The CT of a lung tumour is not: its licence, CC BY-NC 3.0, is not
//! Patina's. `scripts/ibsi-phantoms.py` fetches it, and with
//! `PATINA_IBSI=<its folder>` the ignored tests here check against it too.
//! Reference values: IBSI's compliance spreadsheets, as of December 2026.

use std::path::PathBuf;

use patina_radiomics::{Filter, Law, Levels, Merge, Region, intensity, shape, texture};

#[rustfmt::skip]
const GREY: [f32; 80] = [
    1., 4., 4., 1., 1., 1., 4., 6., 1., 1., 4., 1., 6., 4., 1., 4., 4., 6., 4., 1.,
    1., 4., 4., 1., 1., 1., 1., 6., 1., 1., 1., 1., 3., 1., 1., 4., 4., 6., 1., 1.,
    1., 4., 4., 1., 1., 1., 1., 1., 1., 1., 1., 1., 9., 1., 1., 1., 1., 6., 1., 1.,
    1., 4., 4., 1., 1., 1., 1., 1., 1., 1., 1., 1., 1., 1., 1., 1., 1., 6., 1., 1.,
];

/// The phantom's voxels that are outside.
const OUTSIDE: [usize; 6] = [30, 43, 44, 52, 63, 64];

/// Every feature by name, with the texture merge in front where it matters.
fn measure(whole: &Region, range: [f64; 2], bin: f64) -> Vec<(String, f64)> {
    let kept = whole.within(range);
    let values: Vec<f64> = kept.inside_values().map(f64::from).collect();
    let binned: Vec<f64> = values
        .iter()
        .map(|v| ((v - range[0]) / bin).floor())
        .collect();
    let mut out = Vec::new();
    let mut add = |family: &str, list: Vec<(&str, f64)>| {
        out.extend(list.into_iter().map(|(n, v)| (format!("{family}_{n}"), v)));
    };
    add("shape", shape(whole));
    add("intensity", intensity(&values, None));
    add("levels", intensity(&binned, Some(1.0)));
    let levels = Levels::new(&kept, range[0], bin);
    for (word, merge) in [("average", Merge::Average), ("combine", Merge::Combine)] {
        for (family, list) in texture(&levels, merge) {
            let name = match family {
                "glcm" | "glrlm" => format!("{word} {family}"),
                _ => family.to_owned(),
            };
            add(&name, list);
        }
    }
    out
}

/// Compare with `reference`: within its tolerance, or as close as the three
/// figures it is given in.
fn check(got: &[(String, f64)], reference: &[(&str, f64, f64)]) {
    let mut wrong = Vec::new();
    for (name, want, tolerance) in reference {
        let Some((_, v)) = got.iter().find(|(n, _)| n == name) else {
            wrong.push(format!("{name}: not measured"));
            continue;
        };
        let figure = 10f64.powf(want.abs().max(1e-12).log10().floor() - 2.0);
        if (v - want).abs() > tolerance + 0.5001 * figure {
            wrong.push(format!("{name}: {v}, not {want} ± {tolerance}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "of {}:\n{}",
        reference.len(),
        wrong.join("\n")
    );
}

#[test]
fn the_digital_phantom_gives_the_reference_values() {
    let inside = (0..80).map(|i| !OUTSIDE.contains(&i)).collect();
    let r = Region::new([5, 4, 4], [2.0; 3], GREY.to_vec(), inside).unwrap();
    check(&measure(&r, [1.0, 9.0], 1.0), PHANTOM);
}

/// A region as `scripts/ibsi-phantoms.py` writes it: three sizes and three
/// spacings, then the values, then the mask, all little-endian.
fn read(name: &str) -> Region {
    let folder = std::env::var_os("PATINA_IBSI").expect("PATINA_IBSI is not set");
    let bytes = std::fs::read(PathBuf::from(folder).join(name)).unwrap();
    let four = |i: usize| -> [u8; 4] { bytes[4 * i..4 * i + 4].try_into().unwrap() };
    let size: [usize; 3] = std::array::from_fn(|i| u32::from_le_bytes(four(i)) as usize);
    let spacing = std::array::from_fn(|i| f64::from(f32::from_le_bytes(four(3 + i))));
    let n = size.iter().product::<usize>();
    let values = (0..n).map(|i| f32::from_le_bytes(four(6 + i))).collect();
    let inside = bytes[4 * (6 + n)..].iter().map(|b| *b > 0).collect();
    Region::new(size, spacing, values, inside).unwrap()
}

#[test]
#[ignore = "needs PATINA_IBSI"]
fn the_lung_tumour_gives_the_reference_values() {
    let r = read("ct.bin").resample(2.0).unwrap();
    check(&measure(&r, [-1000.0, 400.0], 25.0), CT);
}

/// What a filter gives inside the lung tumour, against IBSI's values.
fn check_filter(name: &str, f: Filter, reference: &[(&str, f64, f64)]) {
    let r = read(name);
    let kept = r.within([-1000.0, 400.0]);
    let map = f.apply(&r);
    let inside: Vec<f64> = map
        .iter()
        .zip(&kept.inside)
        .filter(|(_, i)| **i)
        .map(|(v, _)| f64::from(*v))
        .collect();
    let got: Vec<_> = intensity(&inside, None)
        .into_iter()
        .map(|(n, v)| (n.to_owned(), v))
        .collect();
    check(&got, reference);
}

#[test]
#[ignore = "needs PATINA_IBSI"]
fn the_laplacian_of_gaussian_gives_the_reference_values() {
    check_filter("ct-1mm.bin", Filter::Log { sigma_mm: 1.5 }, LOG);
}

#[test]
#[ignore = "needs PATINA_IBSI"]
fn the_laws_filter_gives_the_reference_values() {
    let f = Filter::Laws {
        kernels: [Law::L5, Law::E5, Law::E5],
        rotate: true,
        energy: 7,
    };
    check_filter("ct-1mm.bin", f, LAWS);
}

#[test]
#[ignore = "needs PATINA_IBSI"]
fn the_gabor_filter_gives_the_reference_values() {
    let f = Filter::Gabor {
        sigma_mm: 5.0,
        wavelength_mm: 2.0,
        aspect: 1.5,
        step_degrees: 22.5,
    };
    check_filter("ct.bin", f, GABOR);
}

/// IBSI 1, the digital phantom.
#[rustfmt::skip]
const PHANTOM: &[(&str, f64, f64)] = &[
    ("shape_mesh_volume", 556.0, 4.0),
    ("shape_volume", 592.0, 4.0),
    ("shape_surface_area", 388.0, 3.0),
    ("shape_surface_to_volume", 0.698, 0.004),
    ("shape_compactness_1", 0.0411, 0.0003),
    ("shape_compactness_2", 0.599, 0.004),
    ("shape_spherical_disproportion", 1.19, 0.01),
    ("shape_sphericity", 0.843, 0.005),
    ("shape_maximum_diameter", 13.1, 0.1),
    ("shape_major_axis", 11.4, 0.1),
    ("shape_minor_axis", 9.31, 0.06),
    ("shape_least_axis", 8.54, 0.05),
    ("shape_elongation", 0.816, 0.005),
    ("shape_flatness", 0.749, 0.005),
    ("intensity_mean", 2.15, 0.0),
    ("intensity_variance", 3.05, 0.0),
    ("intensity_skewness", 1.08, 0.0),
    ("intensity_kurtosis", -0.355, 0.0),
    ("intensity_median", 1.0, 0.0),
    ("intensity_minimum", 1.0, 0.0),
    ("intensity_p10", 1.0, 0.0),
    ("intensity_p90", 4.0, 0.0),
    ("intensity_maximum", 6.0, 0.0),
    ("intensity_interquartile_range", 3.0, 0.0),
    ("intensity_range", 5.0, 0.0),
    ("intensity_mean_absolute_deviation", 1.55, 0.0),
    ("intensity_robust_mean_absolute_deviation", 1.11, 0.0),
    ("intensity_median_absolute_deviation", 1.15, 0.0),
    ("intensity_coefficient_of_variation", 0.812, 0.0),
    ("intensity_quartile_dispersion", 0.6, 0.0),
    ("intensity_energy", 567.0, 0.0),
    ("intensity_root_mean_square", 2.77, 0.0),
    ("levels_entropy", 1.27, 0.0),
    ("levels_uniformity", 0.512, 0.0),
    ("average glcm_joint_maximum", 0.503, 0.0),
    ("average glcm_joint_average", 2.14, 0.0),
    ("average glcm_joint_variance", 3.1, 0.0),
    ("average glcm_joint_entropy", 2.4, 0.0),
    ("average glcm_difference_average", 1.43, 0.0),
    ("average glcm_difference_variance", 3.06, 0.0),
    ("average glcm_difference_entropy", 1.56, 0.0),
    ("average glcm_sum_average", 4.29, 0.0),
    ("average glcm_sum_variance", 7.07, 0.0),
    ("average glcm_sum_entropy", 1.92, 0.0),
    ("average glcm_angular_second_moment", 0.303, 0.0),
    ("average glcm_contrast", 5.32, 0.0),
    ("average glcm_dissimilarity", 1.43, 0.0),
    ("average glcm_inverse_difference", 0.677, 0.0),
    ("average glcm_normalised_inverse_difference", 0.851, 0.0),
    ("average glcm_inverse_difference_moment", 0.618, 0.0),
    ("average glcm_normalised_inverse_difference_moment", 0.898, 0.0),
    ("average glcm_inverse_variance", 0.0604, 0.0),
    ("average glcm_correlation", 0.157, 0.0),
    ("average glcm_autocorrelation", 5.06, 0.0),
    ("average glcm_cluster_tendency", 7.07, 0.0),
    ("average glcm_cluster_shade", 16.6, 0.0),
    ("average glcm_cluster_prominence", 145.0, 0.0),
    ("average glcm_information_correlation_1", -0.157, 0.0),
    ("average glcm_information_correlation_2", 0.52, 0.0),
    ("combine glcm_joint_maximum", 0.509, 0.0),
    ("combine glcm_joint_average", 2.15, 0.0),
    ("combine glcm_joint_variance", 3.13, 0.0),
    ("combine glcm_joint_entropy", 2.57, 0.0),
    ("combine glcm_difference_average", 1.38, 0.0),
    ("combine glcm_difference_variance", 3.21, 0.0),
    ("combine glcm_difference_entropy", 1.64, 0.0),
    ("combine glcm_sum_average", 4.3, 0.0),
    ("combine glcm_sum_variance", 7.41, 0.0),
    ("combine glcm_sum_entropy", 2.11, 0.0),
    ("combine glcm_angular_second_moment", 0.291, 0.0),
    ("combine glcm_contrast", 5.12, 0.0),
    ("combine glcm_dissimilarity", 1.38, 0.0),
    ("combine glcm_inverse_difference", 0.688, 0.0),
    ("combine glcm_normalised_inverse_difference", 0.856, 0.0),
    ("combine glcm_inverse_difference_moment", 0.631, 0.0),
    ("combine glcm_normalised_inverse_difference_moment", 0.902, 0.0),
    ("combine glcm_inverse_variance", 0.0574, 0.0),
    ("combine glcm_correlation", 0.183, 0.0),
    ("combine glcm_autocorrelation", 5.19, 0.0),
    ("combine glcm_cluster_tendency", 7.41, 0.0),
    ("combine glcm_cluster_shade", 17.4, 0.0),
    ("combine glcm_cluster_prominence", 147.0, 0.0),
    ("combine glcm_information_correlation_1", -0.0288, 0.0),
    ("combine glcm_information_correlation_2", 0.269, 0.0),
    ("average glrlm_short_run_emphasis", 0.705, 0.0),
    ("average glrlm_long_run_emphasis", 3.06, 0.0),
    ("average glrlm_low_grey_level_run_emphasis", 0.603, 0.0),
    ("average glrlm_high_grey_level_run_emphasis", 9.7, 0.0),
    ("average glrlm_short_run_low_grey_level_emphasis", 0.352, 0.0),
    ("average glrlm_short_run_high_grey_level_emphasis", 8.54, 0.0),
    ("average glrlm_long_run_low_grey_level_emphasis", 2.39, 0.0),
    ("average glrlm_long_run_high_grey_level_emphasis", 17.6, 0.0),
    ("average glrlm_grey_level_non_uniformity", 21.8, 0.0),
    ("average glrlm_normalised_grey_level_non_uniformity", 0.43, 0.0),
    ("average glrlm_run_length_non_uniformity", 26.9, 0.0),
    ("average glrlm_normalised_run_length_non_uniformity", 0.513, 0.0),
    ("average glrlm_run_percentage", 0.68, 0.0),
    ("average glrlm_grey_level_variance", 3.46, 0.0),
    ("average glrlm_run_length_variance", 0.574, 0.0),
    ("average glrlm_run_entropy", 2.43, 0.0),
    ("combine glrlm_short_run_emphasis", 0.729, 0.0),
    ("combine glrlm_long_run_emphasis", 2.76, 0.0),
    ("combine glrlm_low_grey_level_run_emphasis", 0.607, 0.0),
    ("combine glrlm_high_grey_level_run_emphasis", 9.64, 0.0),
    ("combine glrlm_short_run_low_grey_level_emphasis", 0.372, 0.0),
    ("combine glrlm_short_run_high_grey_level_emphasis", 8.67, 0.0),
    ("combine glrlm_long_run_low_grey_level_emphasis", 2.16, 0.0),
    ("combine glrlm_long_run_high_grey_level_emphasis", 15.6, 0.0),
    ("combine glrlm_grey_level_non_uniformity", 281.0, 0.0),
    ("combine glrlm_normalised_grey_level_non_uniformity", 0.43, 0.0),
    ("combine glrlm_run_length_non_uniformity", 328.0, 0.0),
    ("combine glrlm_normalised_run_length_non_uniformity", 0.501, 0.0),
    ("combine glrlm_run_percentage", 0.68, 0.0),
    ("combine glrlm_grey_level_variance", 3.48, 0.0),
    ("combine glrlm_run_length_variance", 0.598, 0.0),
    ("combine glrlm_run_entropy", 2.62, 0.0),
    ("glszm_small_zone_emphasis", 0.255, 0.0),
    ("glszm_large_zone_emphasis", 550.0, 0.0),
    ("glszm_low_grey_level_zone_emphasis", 0.253, 0.0),
    ("glszm_high_grey_level_zone_emphasis", 15.6, 0.0),
    ("glszm_small_zone_low_grey_level_emphasis", 0.0256, 0.0),
    ("glszm_small_zone_high_grey_level_emphasis", 2.76, 0.0),
    ("glszm_large_zone_low_grey_level_emphasis", 503.0, 0.0),
    ("glszm_large_zone_high_grey_level_emphasis", 1490.0, 0.0),
    ("glszm_grey_level_non_uniformity", 1.4, 0.0),
    ("glszm_normalised_grey_level_non_uniformity", 0.28, 0.0),
    ("glszm_zone_size_non_uniformity", 1.0, 0.0),
    ("glszm_normalised_zone_size_non_uniformity", 0.2, 0.0),
    ("glszm_zone_percentage", 0.0676, 0.0),
    ("glszm_grey_level_variance", 2.64, 0.0),
    ("glszm_zone_size_variance", 331.0, 0.0),
    ("glszm_zone_size_entropy", 2.32, 0.0),
    ("ngtdm_coarseness", 0.0296, 0.0),
    ("ngtdm_contrast", 0.584, 0.0),
    ("ngtdm_busyness", 6.54, 0.0),
    ("ngtdm_complexity", 13.5, 0.0),
    ("ngtdm_strength", 0.763, 0.0),
    ("ngldm_low_dependence_emphasis", 0.045, 0.0),
    ("ngldm_high_dependence_emphasis", 109.0, 0.0),
    ("ngldm_low_grey_level_count_emphasis", 0.693, 0.0),
    ("ngldm_high_grey_level_count_emphasis", 7.66, 0.0),
    ("ngldm_low_dependence_low_grey_level_emphasis", 0.00963, 0.0),
    ("ngldm_low_dependence_high_grey_level_emphasis", 0.736, 0.0),
    ("ngldm_high_dependence_low_grey_level_emphasis", 102.0, 0.0),
    ("ngldm_high_dependence_high_grey_level_emphasis", 235.0, 0.0),
    ("ngldm_grey_level_non_uniformity", 37.9, 0.0),
    ("ngldm_normalised_grey_level_non_uniformity", 0.512, 0.0),
    ("ngldm_dependence_count_non_uniformity", 4.86, 0.0),
    ("ngldm_normalised_dependence_count_non_uniformity", 0.0657, 0.0),
    ("ngldm_grey_level_variance", 3.05, 0.0),
    ("ngldm_dependence_count_variance", 22.1, 0.0),
    ("ngldm_dependence_count_entropy", 4.4, 0.0),
    ("ngldm_dependence_count_energy", 0.0533, 0.0),
];

/// IBSI 1, the lung tumour, configuration C.
#[rustfmt::skip]
const CT: &[(&str, f64, f64)] = &[
    ("shape_mesh_volume", 367000.0, 6000.0),
    ("shape_volume", 368000.0, 6000.0),
    ("shape_surface_area", 34300.0, 400.0),
    ("shape_surface_to_volume", 0.0934, 0.0007),
    ("shape_compactness_1", 0.0326, 0.0002),
    ("shape_compactness_2", 0.378, 0.004),
    ("shape_spherical_disproportion", 1.38, 0.01),
    ("shape_sphericity", 0.723, 0.003),
    ("shape_maximum_diameter", 125.0, 1.0),
    ("shape_major_axis", 93.3, 0.5),
    ("shape_minor_axis", 82.0, 0.5),
    ("shape_least_axis", 70.9, 0.4),
    ("shape_elongation", 0.879, 0.001),
    ("shape_flatness", 0.76, 0.001),
    ("intensity_mean", -49.0, 2.9),
    ("intensity_variance", 50600.0, 1400.0),
    ("intensity_skewness", -2.14, 0.05),
    ("intensity_kurtosis", 3.53, 0.23),
    ("intensity_median", 40.0, 0.4),
    ("intensity_minimum", -939.0, 4.0),
    ("intensity_p10", -424.0, 14.0),
    ("intensity_p90", 86.0, 0.1),
    ("intensity_maximum", 393.0, 10.0),
    ("intensity_interquartile_range", 67.0, 4.9),
    ("intensity_range", 1330.0, 20.0),
    ("intensity_mean_absolute_deviation", 158.0, 4.0),
    ("intensity_robust_mean_absolute_deviation", 66.8, 3.5),
    ("intensity_median_absolute_deviation", 119.0, 4.0),
    ("intensity_coefficient_of_variation", -4.59, 0.29),
    ("intensity_quartile_dispersion", 1.03, 0.4),
    ("intensity_energy", 2440000000.0, 120000000.0),
    ("intensity_root_mean_square", 230.0, 4.0),
    ("levels_entropy", 3.73, 0.04),
    ("levels_uniformity", 0.14, 0.003),
    ("average glcm_joint_maximum", 0.111, 0.002),
    ("average glcm_joint_average", 39.0, 0.2),
    ("average glcm_joint_variance", 73.7, 2.0),
    ("average glcm_joint_entropy", 6.39, 0.06),
    ("average glcm_difference_average", 2.17, 0.05),
    ("average glcm_difference_variance", 14.4, 0.5),
    ("average glcm_difference_entropy", 2.64, 0.03),
    ("average glcm_sum_average", 78.0, 0.3),
    ("average glcm_sum_variance", 276.0, 8.0),
    ("average glcm_sum_entropy", 4.56, 0.04),
    ("average glcm_angular_second_moment", 0.045, 0.001),
    ("average glcm_contrast", 19.2, 0.7),
    ("average glcm_dissimilarity", 2.17, 0.05),
    ("average glcm_inverse_difference", 0.582, 0.004),
    ("average glcm_normalised_inverse_difference", 0.966, 0.001),
    ("average glcm_inverse_difference_moment", 0.547, 0.004),
    ("average glcm_normalised_inverse_difference_moment", 0.994, 0.001),
    ("average glcm_inverse_variance", 0.39, 0.003),
    ("average glcm_correlation", 0.869, 0.001),
    ("average glcm_autocorrelation", 1580.0, 10.0),
    ("average glcm_cluster_tendency", 276.0, 8.0),
    ("average glcm_cluster_shade", -10600.0, 300.0),
    ("average glcm_cluster_prominence", 569000.0, 11000.0),
    ("average glcm_information_correlation_1", -0.236, 0.001),
    ("average glcm_information_correlation_2", 0.9, 0.001),
    ("combine glcm_joint_maximum", 0.111, 0.002),
    ("combine glcm_joint_average", 39.0, 0.2),
    ("combine glcm_joint_variance", 73.8, 2.0),
    ("combine glcm_joint_entropy", 6.42, 0.06),
    ("combine glcm_difference_average", 2.16, 0.05),
    ("combine glcm_difference_variance", 14.4, 0.5),
    ("combine glcm_difference_entropy", 2.64, 0.03),
    ("combine glcm_sum_average", 78.0, 0.3),
    ("combine glcm_sum_variance", 276.0, 8.0),
    ("combine glcm_sum_entropy", 4.56, 0.04),
    ("combine glcm_angular_second_moment", 0.0447, 0.001),
    ("combine glcm_contrast", 19.1, 0.7),
    ("combine glcm_dissimilarity", 2.16, 0.05),
    ("combine glcm_inverse_difference", 0.583, 0.004),
    ("combine glcm_normalised_inverse_difference", 0.966, 0.001),
    ("combine glcm_inverse_difference_moment", 0.548, 0.004),
    ("combine glcm_normalised_inverse_difference_moment", 0.994, 0.001),
    ("combine glcm_inverse_variance", 0.39, 0.003),
    ("combine glcm_correlation", 0.871, 0.001),
    ("combine glcm_autocorrelation", 1580.0, 10.0),
    ("combine glcm_cluster_tendency", 276.0, 8.0),
    ("combine glcm_cluster_shade", -10600.0, 300.0),
    ("combine glcm_cluster_prominence", 570000.0, 11000.0),
    ("combine glcm_information_correlation_1", -0.228, 0.001),
    ("combine glcm_information_correlation_2", 0.899, 0.001),
    ("average glrlm_short_run_emphasis", 0.786, 0.003),
    ("average glrlm_long_run_emphasis", 3.31, 0.04),
    ("average glrlm_low_grey_level_run_emphasis", 0.00155, 5e-05),
    ("average glrlm_high_grey_level_run_emphasis", 1470.0, 10.0),
    ("average glrlm_short_run_low_grey_level_emphasis", 0.00136, 5e-05),
    ("average glrlm_short_run_high_grey_level_emphasis", 1100.0, 10.0),
    ("average glrlm_long_run_low_grey_level_emphasis", 0.00317, 4e-05),
    ("average glrlm_long_run_high_grey_level_emphasis", 5590.0, 80.0),
    ("average glrlm_grey_level_non_uniformity", 3180.0, 10.0),
    ("average glrlm_normalised_grey_level_non_uniformity", 0.102, 0.003),
    ("average glrlm_run_length_non_uniformity", 18000.0, 500.0),
    ("average glrlm_normalised_run_length_non_uniformity", 0.574, 0.004),
    ("average glrlm_run_percentage", 0.679, 0.003),
    ("average glrlm_grey_level_variance", 101.0, 3.0),
    ("average glrlm_run_length_variance", 1.12, 0.02),
    ("average glrlm_run_entropy", 5.35, 0.03),
    ("combine glrlm_short_run_emphasis", 0.787, 0.003),
    ("combine glrlm_long_run_emphasis", 3.28, 0.04),
    ("combine glrlm_low_grey_level_run_emphasis", 0.00155, 5e-05),
    ("combine glrlm_high_grey_level_run_emphasis", 1470.0, 10.0),
    ("combine glrlm_short_run_low_grey_level_emphasis", 0.00136, 5e-05),
    ("combine glrlm_short_run_high_grey_level_emphasis", 1100.0, 10.0),
    ("combine glrlm_long_run_low_grey_level_emphasis", 0.00314, 4e-05),
    ("combine glrlm_long_run_high_grey_level_emphasis", 5530.0, 80.0),
    ("combine glrlm_grey_level_non_uniformity", 41300.0, 100.0),
    ("combine glrlm_normalised_grey_level_non_uniformity", 0.102, 0.003),
    ("combine glrlm_run_length_non_uniformity", 234000.0, 6000.0),
    ("combine glrlm_normalised_run_length_non_uniformity", 0.575, 0.004),
    ("combine glrlm_run_percentage", 0.679, 0.003),
    ("combine glrlm_grey_level_variance", 101.0, 3.0),
    ("combine glrlm_run_length_variance", 1.11, 0.02),
    ("combine glrlm_run_entropy", 5.35, 0.03),
    ("glszm_small_zone_emphasis", 0.695, 0.001),
    ("glszm_large_zone_emphasis", 38900.0, 900.0),
    ("glszm_low_grey_level_zone_emphasis", 0.00235, 6e-05),
    ("glszm_high_grey_level_zone_emphasis", 971.0, 7.0),
    ("glszm_small_zone_low_grey_level_emphasis", 0.0016, 4e-05),
    ("glszm_small_zone_high_grey_level_emphasis", 657.0, 4.0),
    ("glszm_large_zone_low_grey_level_emphasis", 21.6, 0.5),
    ("glszm_large_zone_high_grey_level_emphasis", 70700000.0, 1500000.0),
    ("glszm_grey_level_non_uniformity", 195.0, 6.0),
    ("glszm_normalised_grey_level_non_uniformity", 0.0286, 0.0003),
    ("glszm_zone_size_non_uniformity", 3040.0, 100.0),
    ("glszm_normalised_zone_size_non_uniformity", 0.447, 0.001),
    ("glszm_zone_percentage", 0.148, 0.003),
    ("glszm_grey_level_variance", 106.0, 1.0),
    ("glszm_zone_size_variance", 38900.0, 900.0),
    ("glszm_zone_size_entropy", 7.0, 0.01),
    ("ngtdm_coarseness", 0.000216, 4e-06),
    ("ngtdm_contrast", 0.0873, 0.0019),
    ("ngtdm_busyness", 1.39, 0.01),
    ("ngtdm_complexity", 1810.0, 60.0),
    ("ngtdm_strength", 0.651, 0.015),
    ("ngldm_low_dependence_emphasis", 0.137, 0.003),
    ("ngldm_high_dependence_emphasis", 126.0, 2.0),
    ("ngldm_low_grey_level_count_emphasis", 0.0013, 4e-05),
    ("ngldm_high_grey_level_count_emphasis", 1570.0, 10.0),
    ("ngldm_low_dependence_low_grey_level_emphasis", 0.000306, 1.2e-05),
    ("ngldm_low_dependence_high_grey_level_emphasis", 141.0, 2.0),
    ("ngldm_high_dependence_low_grey_level_emphasis", 0.0828, 0.0003),
    ("ngldm_high_dependence_high_grey_level_emphasis", 227000.0, 3000.0),
    ("ngldm_grey_level_non_uniformity", 6420.0, 10.0),
    ("ngldm_normalised_grey_level_non_uniformity", 0.14, 0.003),
    ("ngldm_dependence_count_non_uniformity", 2450.0, 60.0),
    ("ngldm_normalised_dependence_count_non_uniformity", 0.0532, 0.0005),
    ("ngldm_grey_level_variance", 81.1, 2.1),
    ("ngldm_dependence_count_variance", 39.2, 0.1),
    ("ngldm_dependence_count_entropy", 7.54, 0.03),
    ("ngldm_dependence_count_energy", 0.00789, 0.00011),
];

/// IBSI 2, phase 2, filter 3.B.
#[rustfmt::skip]
const LOG: &[(&str, f64, f64)] = &[
    ("mean", -2.94, 0.2),
    ("variance", 720.0, 33.0),
    ("skewness", 0.428, 0.009),
    ("kurtosis", 6.13, 0.27),
    ("median", -0.919, 0.024),
    ("minimum", -173.0, 5.0),
    ("p10", -32.2, 0.5),
    ("p90", 17.4, 1.9),
    ("maximum", 204.0, 1.0),
    ("interquartile_range", 11.4, 0.3),
    ("range", 377.0, 5.0),
    ("mean_absolute_deviation", 15.5, 0.4),
    ("robust_mean_absolute_deviation", 6.37, 0.19),
    ("median_absolute_deviation", 15.3, 0.4),
    ("coefficient_of_variation", -9.12, 1.63),
    ("quartile_dispersion", -2.34, 0.07),
    ("energy", 261000000.0, 19000000.0),
    ("root_mean_square", 27.0, 0.6),
];

/// IBSI 2, phase 2, filter 4.B.
#[rustfmt::skip]
const LAWS: &[(&str, f64, f64)] = &[
    ("mean", 142.0, 3.0),
    ("variance", 11100.0, 300.0),
    ("skewness", 0.645, 0.028),
    ("kurtosis", -0.711, 0.044),
    ("median", 113.0, 4.0),
    ("minimum", 28.5, 0.1),
    ("p10", 35.6, 0.1),
    ("p90", 293.0, 4.0),
    ("maximum", 525.0, 1.0),
    ("interquartile_range", 188.0, 4.0),
    ("range", 496.0, 1.0),
    ("mean_absolute_deviation", 92.4, 1.4),
    ("robust_mean_absolute_deviation", 75.9, 1.4),
    ("median_absolute_deviation", 90.8, 1.6),
    ("coefficient_of_variation", 0.743, 0.005),
    ("quartile_dispersion", 0.699, 0.003),
    ("energy", 11200000000.0, 700000000.0),
    ("root_mean_square", 177.0, 3.0),
];

/// IBSI 2, phase 2, filter 5.A.
#[rustfmt::skip]
const GABOR: &[(&str, f64, f64)] = &[
    ("mean", 103.0, 1.0),
    ("variance", 1040.0, 10.0),
    ("skewness", 1.31, 0.03),
    ("kurtosis", 2.84, 0.14),
    ("median", 97.0, 1.3),
    ("minimum", 31.4, 0.5),
    ("p10", 68.8, 0.9),
    ("p90", 145.0, 2.0),
    ("maximum", 354.0, 5.0),
    ("interquartile_range", 37.2, 0.6),
    ("range", 322.0, 5.0),
    ("mean_absolute_deviation", 24.2, 0.4),
    ("robust_mean_absolute_deviation", 15.8, 0.2),
    ("median_absolute_deviation", 23.7, 0.4),
    ("coefficient_of_variation", 0.313, 0.003),
    ("quartile_dispersion", 0.187, 0.001),
    ("energy", 1460000000.0, 20000000.0),
    ("root_mean_square", 108.0, 2.0),
];
