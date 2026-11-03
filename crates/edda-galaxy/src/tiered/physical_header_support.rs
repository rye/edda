//! Compile gate for S11. No actual report or PostgreSQL is opened by its pure tests.
use super::*;
use crate::tiered::SPANSH_TRANSFORMATION;
// The unchanged shared modules expose optional full-value and stream entry points.
// S11 uses only headers-only validation and parser::VERSION; this test-only include
// does not make unrelated optional entry points into an operational dependency.
#[allow(dead_code)]
#[path = "../../../../apps/edda-galaxy-sync/src/parser.rs"]
pub(super) mod parser;
#[allow(dead_code)]
#[path = "../../../../apps/edda-galaxy-sync/tests/tiered_measurement/report.rs"]
pub(super) mod report;
#[path = "../../../../apps/edda-galaxy-sync/tests/tiered_measurement/report_auth.rs"]
pub(super) mod report_auth;
