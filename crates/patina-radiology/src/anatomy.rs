//! What is asked of outlines of anatomy that Patina saved
//! ([`crate::label_map`]), wherever they are shown.

/// What a Patina file names as its manufacturer.
pub const MAKER: &str = "Patina";

/// Groups a list of anatomy is folded into, in its order.
pub const GROUPS: [&str; 4] = ["Organs", "Heart and vessels", "Bones", "Muscles"];

/// The place in [`GROUPS`] of a structure, by the name Patina gives it. An
/// unknown one counts as an organ.
pub fn group(name: &str) -> usize {
    let name = name.to_lowercase();
    let has = |words: &[&str]| {
        name.split(' ')
            .any(|w| words.contains(&w.trim_end_matches('s')))
    };
    if has(&[
        "vertebra",
        "rib",
        "sacrum",
        "humeru",
        "scapula",
        "clavicle",
        "femur",
        "bone",
        "skull",
        "sternum",
        "cartilage",
    ]) {
        2
    } else if has(&["muscle", "gluteu", "iliopsoa"]) {
        3
    } else if has(&[
        "heart", "atrial", "aorta", "artery", "vein", "trunk", "cava",
    ]) {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::group;

    #[test]
    fn names_fall_in_their_groups() {
        for (name, g) in [
            ("Liver", 0),
            ("Left kidney cyst", 0),
            ("Spinal cord", 0),
            ("Left atrial appendage", 1),
            ("Portal vein and splenic vein", 1),
            ("Superior vena cava", 1),
            ("Right hip bone", 2),
            ("Left rib 12", 2),
            ("Costal cartilages", 2),
            ("Left deep back muscles", 3),
            ("Right gluteus maximus", 3),
            ("Left iliopsoas", 3),
        ] {
            assert_eq!(group(name), g, "{name}");
        }
    }
}
