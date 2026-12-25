# A patched copy of hayro-jpeg2000

This is [hayro-jpeg2000](https://crates.io/crates/hayro-jpeg2000) 0.6.0 by
Laurenz Stampfl (MIT or Apache-2.0, both licences are beside this file), without
its examples and tests.

**What is changed:** `MAX_LAYER_COUNT` in `src/j2c/codestream.rs` is 254 instead
of 32. JPEG 2000 allows 65,535 quality layers. Some public slides, such as the
multiplex slide of HTAN SARDANA, have 33, and every decoder Patina could use
stops at 32 (#295, #503).

**When to remove it:** when a release of hayro-jpeg2000 reads more than 32
layers. Then `crates/patina-slide/Cargo.toml` can name the release again. The
test `reads_33_quality_layers` in `crates/patina-slide/src/jpeg2000.rs` says
whether it does.
