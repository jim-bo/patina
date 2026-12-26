//! Cohort studies: does what a scan shows of a tumour go with how long
//! patients live, and with the immune cells in it?
//!
//! A study is a recipe and a table of patients ([`recipe`]). Every outlined
//! tumour is measured ([`measure`]); the features form a network
//! ([`network`]), and patients are put in groups by how much it takes to turn
//! one's features into another's over that network ([`transport`],
//! [`groups`]); the groups are held against survival, clinical variables and
//! immune cells ([`study`], [`cells`]) and against other ways to group the
//! same patients ([`report`]).
//!
//! The method is that of Oh et al., Comput Struct Biotechnol J 2025,
//! doi:10.1016/j.csbj.2025.10.066, written from the paper.

pub mod cells;
pub mod cli;
pub mod groups;
pub mod measure;
pub mod network;
pub mod recipe;
pub mod report;
pub mod study;
pub mod transport;
