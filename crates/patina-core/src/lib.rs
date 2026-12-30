//! Core types and traits for Patina.
//!
//! This crate holds everything the viewer, the future server and the future
//! browser build share. It never depends on egui, wgpu or a slide-reading
//! library, so it compiles for `wasm32-unknown-unknown` and can be tested
//! headless.
//!
//! The two traits that keep the optional server and the web build cheap are
//! both async and live here:
//!
//! * [`TileSource`]: where pixels come from (a local file, a server, OME-Zarr).
//! * [`ProjectStore`]: where projects and annotations live (a local SQLite
//!   file, or a server).

pub mod access;
pub mod analysis;
pub mod annotation;
pub mod args;
pub mod cache;
pub mod case_approval;
pub mod cell_sets;
pub mod channels;
pub mod clinical;
pub mod clinical_import;
pub mod clinical_stats;
pub mod coverage;
pub mod detection;
pub mod display;
pub mod error;
pub mod explore;
pub mod files;
pub mod genes;
pub mod geojson;
pub mod histogram;
pub mod home;
pub mod labels;
pub mod mapping;
pub mod mapping_draft;
pub mod markers;
pub mod measured;
pub mod metadata_csv;
pub mod multiplex;
pub mod multiplex_qc;
pub mod notes;
pub mod people;
pub mod personal;
pub mod phi_rules;
pub mod phi_standing;
pub mod phi_triage;
pub mod pixel_classifier;
pub mod prediction;
pub mod prediction_fit;
pub mod project;
pub mod review;
pub mod review_sheet;
pub mod review_triage;
pub mod saved_panel;
pub mod scans;
pub mod setup;
pub mod slide_cells;
pub mod source;
pub mod spatial;
pub mod stain;
pub mod study;
pub mod study_results;
pub mod synthetic;
pub mod terms;
pub mod time;
pub mod transform;
pub mod viewport;
pub mod views;
pub mod wand;
pub mod wire;
pub mod work;
pub mod workflow;

pub use access::{Access, Action, GroupRole, PermissionLevel};
pub use analysis::{Detector, DetectorOutput, JobStatus, Plan, Progress, Region, Share};
pub use annotation::{Annotation, Annotations, PathClass, Shape};
pub use cache::{CacheStats, CachedSource, LruCache, Weigh};
pub use channels::{
    ChannelDisplay, ChannelInfo, Channels, PixelType, StainRecord, composite, hidden_channels,
    hidden_note, is_mask_channel,
};
pub use detection::{Detection, Detections, MOST_SENT, Ring};
pub use display::DisplayAdjust;
pub use error::{PatinaError, Result};
pub use histogram::{ChannelStats, RangePreset, channel_stats, stats_level};
pub use prediction::{
    ColorMap, PredictionData, PredictionDisplay, PredictionLayer, PredictionMap,
    PredictionProvenance, PredictionSummary, PredictionTile, ScoredPoint, ScoredPoints,
};
pub use project::{
    AnnotationSet, CheckPoints, CheckResult, Dataset, DatasetId, Details, DetectionPart,
    DisplaySettings, KEY_PHI_CHECK, KEY_PHI_REPORT, KeyValue, KvCondition, MemoryStore, NewSlide,
    Op, ProjectId, ProjectInfo, ProjectStore, RegistrationId, RegistrationRecord, Restored,
    RevisionInfo, SOURCE_PHI, SOURCE_READER, SOURCE_USER, Scope, Slide, SlideFiles, SlideFilter,
    SlideId, SlideQuery, SlideRef, SlideUpdate, Tag, TagId, TrashEntry, TrashedPhi, TrashedSlide,
};
pub use source::{LevelInfo, SlideInfo, Tile, TileData, TileFormat, TileKey, TileSource, WithInfo};
pub use synthetic::{SYNTHETIC_URI, SyntheticCell, SyntheticSource};
pub use transform::{DisplacementField, PointPair, Transform};
pub use viewport::{Rect, Vec2, Viewport, VisibleTile};
pub use views::{ChannelView, ViewChannel, minerva_views};

/// `Send + Sync` on native targets and nothing on wasm32, where futures and
/// handles are single-threaded.
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSendSync: Send + Sync {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + Sync + ?Sized> MaybeSendSync for T {}

/// `Send + Sync` on native targets and nothing on wasm32, where futures and
/// handles are single-threaded.
#[cfg(target_arch = "wasm32")]
pub trait MaybeSendSync {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> MaybeSendSync for T {}
