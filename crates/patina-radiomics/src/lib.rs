//! Radiomic features: numbers that describe an outlined region on a scan.
//!
//! The definitions are those of the Image Biomarker Standardisation
//! Initiative (IBSI): Zwanenburg et al., Radiology 2020,
//! doi:10.1148/radiol.2020191145, and for the filters Whybra et al.,
//! Radiology 2024, doi:10.1148/radiol.231319. The reference manual is
//! arXiv:1612.07003. `tests/ibsi.rs` checks every feature here that has a
//! reference value against it.
//!
//! [`features`] takes a [`Region`], the scan's values around the outline and
//! which voxels are inside, and gives each feature by name. It resamples to
//! even voxels first, so that patients scanned with different slice spacing
//! can be compared.

#![deny(missing_docs)]

mod filter;
mod intensity;
mod region;
mod shape;
mod texture;

pub use filter::{Filter, Law};
pub use intensity::intensity;
pub use region::Region;
pub use shape::shape;
pub use texture::{Levels, Merge, glcm, glrlm, glszm, ngldm, ngtdm, texture};

/// Why a region can't be measured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// One feature: its name and value.
pub type Feature = (String, f64);

/// How to measure.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Voxel edge after resampling, in mm.
    pub voxel_mm: f64,
    /// Voxels outside this range are left out of the intensity and texture
    /// features (IBSI's re-segmentation). The shape keeps them.
    pub range: [f64; 2],
    /// Width of the grey levels textures are counted in; the first starts
    /// at the lower end of `range`.
    pub bin_width: f64,
    /// Texture matrices of the 13 directions: one of features averaged, or
    /// one matrix of them all.
    pub merge: Merge,
    /// Filters whose results are described as intensities.
    pub filters: Vec<Filter>,
}

/// The settings that can be chosen by name ([`Settings::named`]), and what
/// they are for.
pub const NAMED: [(&str, &str); 2] = [
    ("ct", "Any outline on CT"),
    ("lung-ct", "A lung tumour on CT, with filters"),
];

impl Settings {
    /// One of [`NAMED`].
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "ct" => Some(Self::ct()),
            "lung-ct" => Some(Self::lung_ct()),
            _ => None,
        }
    }

    /// For any organ, bone or lesion on CT: 1 mm voxels, every value from
    /// air to dense bone, grey levels 25 HU wide and no filters.
    pub fn ct() -> Self {
        Self {
            voxel_mm: 1.0,
            range: [-1024.0, 3071.0],
            bin_width: 25.0,
            merge: Merge::Average,
            filters: Vec::new(),
        }
    }

    /// Those of Oh et al. 2025 (doi:10.1016/j.csbj.2025.10.066) for lung CT:
    /// 1 mm voxels, −1000 to 300 HU in steps of 5, and Laplacian of Gaussian,
    /// Laws and Gabor filters. The paper's supplement names two Laws filters
    /// (E5E5E5 and S5S5S5) and the Gabor filter with their settings; it
    /// doesn't give the Laplacian of Gaussian's width, which is assumed here.
    pub fn lung_ct() -> Self {
        let laws = |l| Filter::Laws {
            kernels: [l; 3],
            rotate: false,
            energy: 1,
        };
        Self {
            voxel_mm: 1.0,
            range: [-1000.0, 300.0],
            bin_width: 5.0,
            merge: Merge::Average,
            filters: vec![
                Filter::Log { sigma_mm: 1.5 },
                Filter::Log { sigma_mm: 3.0 },
                laws(Law::L5),
                laws(Law::E5),
                laws(Law::S5),
                Filter::Gabor {
                    sigma_mm: 4.0,
                    wavelength_mm: 8.0,
                    aspect: 1.5,
                    step_degrees: 30.0,
                },
            ],
        }
    }
}

/// The unit of a feature measured on CT, by its name from [`features`]. None
/// for a feature without one: a ratio, a texture, or a filter's result.
pub fn unit_on_ct(name: &str) -> Option<&'static str> {
    if let Some(shape) = name.strip_prefix("shape_") {
        return match shape {
            "volume" | "mesh_volume" => Some("mm³"),
            "surface_area" => Some("mm²"),
            "surface_to_volume" => Some("1/mm"),
            "maximum_diameter" | "major_axis" | "minor_axis" | "least_axis" => Some("mm"),
            _ => None,
        };
    }
    match name.strip_prefix("intensity_")? {
        "variance" | "energy" => Some("HU²"),
        "skewness"
        | "kurtosis"
        | "coefficient_of_variation"
        | "quartile_dispersion"
        | "entropy"
        | "uniformity" => None,
        _ => Some("HU"),
    }
}

/// The fewest voxels, after resampling, that a region must have: below this
/// textures say more about the grid than the tissue.
pub const FEWEST_VOXELS: usize = 27;

/// Every feature of `region`, in a fixed order for given `settings`.
///
/// A feature that the region doesn't define (the skewness of a flat region,
/// say) is NaN, so that every region gives the same names.
pub fn features(region: &Region, settings: &Settings) -> Result<Vec<Feature>, Error> {
    let even = region.resample(settings.voxel_mm)?;
    let even = even.crop(
        settings
            .filters
            .iter()
            .map(|f| f.reach_mm())
            .fold(1.0, f64::max),
    );
    if even.count() < FEWEST_VOXELS {
        return Err(Error(format!(
            "the outline holds {} voxels of {} mm, too few to measure ({FEWEST_VOXELS} needed)",
            even.count(),
            settings.voxel_mm
        )));
    }
    let kept = even.within(settings.range);
    if kept.count() < FEWEST_VOXELS {
        return Err(Error(format!(
            "almost nothing in the outline lies between {} and {}",
            settings.range[0], settings.range[1]
        )));
    }
    let mut out = Vec::new();
    let mut add = |family: &str, list: Vec<(&'static str, f64)>| {
        out.extend(list.into_iter().map(|(n, v)| (format!("{family}_{n}"), v)));
    };
    add("shape", shape(&even));
    let values = |r: &Region| -> Vec<f64> { r.inside_values().map(f64::from).collect() };
    add(
        "intensity",
        intensity(&values(&kept), Some(settings.bin_width)),
    );
    let levels = Levels::new(&kept, settings.range[0], settings.bin_width);
    for (family, list) in texture(&levels, settings.merge) {
        add(family, list);
    }
    for f in &settings.filters {
        let map = f.apply(&even);
        let inside: Vec<f64> = map
            .iter()
            .zip(&kept.inside)
            .filter(|(_, i)| **i)
            .map(|(v, _)| f64::from(*v))
            .collect();
        add(&f.name(), intensity(&inside, None));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_follow_the_names() {
        let n = 9usize;
        let values: Vec<f32> = (0..n * n * n).map(|i| (i % 41) as f32).collect();
        let ball = Region::new([n; 3], [1.0; 3], values, vec![true; n * n * n]).unwrap();
        for (name, _) in NAMED {
            let settings = Settings::named(name).unwrap();
            let all = features(&ball, &settings).unwrap();
            let with = all.iter().filter(|f| unit_on_ct(&f.0).is_some()).count();
            // 8 of the 14 of the shape and 16 of the 22 of the intensity.
            assert_eq!(with, 24, "{name}");
        }
        assert!(Settings::named("mr").is_none());
        assert_eq!(unit_on_ct("shape_volume"), Some("mm³"));
        assert_eq!(unit_on_ct("intensity_mean"), Some("HU"));
        assert_eq!(unit_on_ct("glcm_contrast"), None);
    }
}
