//! DataContractGate core library.
//!
//! Exposes the pure, dependency-light pieces of the validation engine so they
//! can be re-used by auxiliary binaries (demos, benchmarks, one-off tools)
//! without pulling in the Axum / sqlx server stack.
//!
//! The server binary (`src/main.rs`) re-exports these modules at the crate
//! root so existing `crate::contract::...` / `crate::validation::...` paths
//! inside submodules (`error.rs`, `ingest.rs`, `storage.rs`) continue to
//! resolve unchanged.

pub mod batch_check;
pub mod batch_rules;
pub mod cli;
pub mod contract;
pub mod contract_diff;
pub mod dbt_export;
pub mod dbt_yaml;
pub mod demo_seed;
pub mod drop_mode;
pub mod error;
pub mod infer;
pub mod infer_avro;
pub mod infer_proto;
pub mod json_schema;
pub mod odcs;
pub mod payload_redaction;
pub mod rate_limit;
pub mod request_limits;
pub mod review;
pub mod route_check;
pub mod scaffold;
pub mod sql_dialect;
pub mod synth;
pub mod transform;
pub mod validation;

#[cfg(test)]
mod yaml_parser;

#[cfg(test)]
mod catalog_seed_tests;

#[cfg(test)]
mod contract_chain_tests;
