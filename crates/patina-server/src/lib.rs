//! Placeholder for the optional Patina server.
//!
//! The server is never required: the desktop app works fully on its own. When
//! built (Phase 5), this crate becomes an axum service that serves tiles and
//! projects to the desktop app and a browser build, through the same
//! `TileSource` and `ProjectStore` traits the
//! desktop uses locally. A hospital can run it centrally, or a user can run
//! `patina serve` on their own machine.
//!
//! For now it only records the planned HTTP routes so the client side can be
//! designed against them.

/// The planned HTTP routes. Subject to change until Phase 5.
pub mod routes {
    /// `GET`: slides the caller may see.
    pub const SLIDES: &str = "/slides";
    /// `GET`: `SlideInfo` as JSON.
    pub const SLIDE_INFO: &str = "/slides/{id}/info";
    /// `GET`: one tile of the regular grid, as encoded bytes.
    pub const TILE: &str = "/slides/{id}/tiles/{level}/{col}/{row}";
    /// `GET` / `PUT`: GeoJSON annotations with a revision number.
    pub const ANNOTATIONS: &str = "/slides/{id}/annotations";
}

/// The message `patina-server` prints until the server exists.
pub const NOT_YET: &str = "patina-server is a placeholder: the optional server is planned for Phase 5. \
The desktop app does not need it.";
