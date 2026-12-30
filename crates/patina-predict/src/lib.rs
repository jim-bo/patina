//! Slide-level prediction: can an outcome, such as a tumour's mutation, be
//! read from a patient's slides?
//!
//! A study is a file ([`study`]) that names a table of patients, their
//! slides' embeddings and what counts as positive. Before anything is
//! learned, the patients are divided ([`split`]): a test set kept back, and
//! folds for training, with every hospital whole on one side. The division is
//! then locked ([`lock`]), so that a result can't be improved by moving
//! patients.

pub mod cli;
pub mod local;
pub mod lock;
pub mod logistic;
pub mod model;
pub mod report;
pub mod run;
pub mod scale;
pub mod split;
pub mod study;
pub mod train;
