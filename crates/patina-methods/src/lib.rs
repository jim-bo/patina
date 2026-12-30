//! Methods that are not part of Patina: a folder with a `method.toml` that
//! says what the method is, the command that runs it, and its parameters.
//!
//! Patina runs the command beside itself. It writes a request to a job folder,
//! reads progress from the command's output, and reads the results from the
//! folder's `out/`. The contract is in `docs/outside-methods.md`.
//!
//! [`Run::start`] is the only way to start one, and it refuses unless
//! outside methods are switched on, a person agreed to this method as it is
//! now ([`Consent`]), and the slide holds no patient details ([`cleared`]).
//! A plain command runs as the person who started Patina: nothing here stops
//! it from reading other files or using the network.

mod consent;
mod manifest;
mod params;
mod results;
mod run;

pub use consent::{Consent, cleared};
pub use manifest::{Method, Modality, Scope, load_dir};
pub use results::{Layer, Results, Summary};
pub use run::{Failure, Planned, Progress, Request, Run, SlideInput, outlines_digest};
