//! `--stats`: timings of startup, drawing and key handling, gathered
//! during the run and printed as a text report when ghh exits.

pub mod collector;
pub mod metric;
pub mod report;

pub use collector::StatsCollector;
