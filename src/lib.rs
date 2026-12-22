//! Solve p-median facility location problems.
//!
//! A Rust port of <https://github.com/ralaruri/p-median-python>. The workflow is:
//!
//! 1. Read points (id, name, latitude, longitude, optional weight and existing flag).
//! 2. Build an origin-destination cost matrix of great-circle distances, optionally
//!    weighted by the demand at each point ([`data::CostMatrix::from_points`]).
//! 3. Choose `p` facilities that minimize total (weighted) distance from every demand
//!    point to its nearest facility, exactly ([`solve::solve_exact`]) or with a fast
//!    heuristic ([`solve::solve_heuristic`]).
//! 4. Write the demand-to-facility edge list and an interactive HTML map
//!    ([`report::render_html`]).
#![forbid(unsafe_code)]

pub mod data;
pub mod geo;
pub mod report;
pub mod solve;
