//! `contractgate route-check` subcommand: repeat-run route check (AISchemaGate).
//!
//! Evaluates a recorded agent route against a policy across N repeated runs
//! of the same case, failing if any run skips a required step or breaks
//! ordering. `--local` runs the same pure evaluator offline (no network, no
//! API key) for quick iteration; otherwise this POSTs to the gateway's
//! `POST /route-check`.
//!
//! Exit codes:
//!   0 - PASS
//!   1 - FAIL (release-blocking: at least one run had a violation)
//!   2 - the check could not run (bad file, network error, 4xx/5xx)
//!
//! A missing API key (non-`--local` mode) still exits 11, as for every other
//! command that talks to the gateway.

use crate::cli::{client::GatewayClient, config::CliConfig, output};
use crate::route_check::{self, Case, Policy, RouteCheckRequest, RouteCheckResult, Trace};
use anyhow::{Context, Result};
use clap::Args;
use std::path::PathBuf;

/// Exit code: PASS.
pub const EXIT_PASS: i32 = 0;
/// Exit code: FAIL (release-blocking).
pub const EXIT_FAIL: i32 = 1;
/// Exit code: the check could not run.
pub const EXIT_ERROR: i32 = 2;

#[derive(Args, Debug)]
pub struct RouteCheckArgs {
    /// JSON file holding `{case, policy}` (and optionally `traces`).
    #[arg(long)]
    pub case: PathBuf,

    /// JSON file holding a traces array, or `{"traces": [...]}`. Required
    /// unless the --case file already carries `traces`.
    #[arg(long)]
    pub traces: Option<PathBuf>,

    /// Override `runs` sent in the request (must equal traces.length).
    #[arg(long)]
    pub runs: Option<usize>,

    /// Emit the full JSON result instead of the readable summary.
    #[arg(long)]
    pub json: bool,

    /// Evaluate offline with the local evaluator. No network, no API key.
    #[arg(long)]
    pub local: bool,
}

#[derive(serde::Deserialize)]
struct CaseFile {
    case: Case,
    #[serde(default)]
    policy: Policy,
    #[serde(default)]
    traces: Option<Vec<Trace>>,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum TracesFile {
    Array(Vec<Trace>),
    Wrapped { traces: Vec<Trace> },
}

fn read_json<T: serde::de::DeserializeOwned>(path: &PathBuf) -> Result<T> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

pub fn run(args: &RouteCheckArgs, cfg: &CliConfig, api_key: Option<&str>) -> Result<i32> {
    let mode = if args.json {
        output::Mode::Json
    } else {
        output::Mode::Human
    };
    let fail = |msg: String| -> Result<i32> {
        output::err(
            mode,
            &format!("error: {msg}"),
            &serde_json::json!({"error": msg}),
        );
        Ok(EXIT_ERROR)
    };

    let case_file: CaseFile = match read_json(&args.case) {
        Ok(c) => c,
        Err(e) => return fail(format!("{e:#}")),
    };

    let traces = match (&args.traces, case_file.traces) {
        (Some(path), _) => match read_json::<TracesFile>(path) {
            Ok(TracesFile::Array(t)) => t,
            Ok(TracesFile::Wrapped { traces }) => traces,
            Err(e) => return fail(format!("{e:#}")),
        },
        (None, Some(t)) => t,
        (None, None) => {
            return fail("no traces: pass --traces <file> or include traces in --case".to_string())
        }
    };

    let req = RouteCheckRequest {
        case: case_file.case,
        policy: case_file.policy,
        runs: args.runs,
        traces,
    };

    let result: RouteCheckResult = if args.local {
        match route_check::route_check(&req) {
            Ok(r) => r,
            Err(e) => return fail(e),
        }
    } else {
        // main.rs resolves the API key before calling run() in non-local mode.
        let key = api_key.context("API key required for a non-local route check")?;
        let client = GatewayClient::new(&cfg.gateway.url, key)?;
        match client.post("/route-check", &req) {
            Ok(r) => r,
            Err(e) => return fail(format!("{e:#}")),
        }
    };

    print_result(&result, mode);
    Ok(if result.verdict == "FAIL" {
        EXIT_FAIL
    } else {
        EXIT_PASS
    })
}

fn print_result(result: &RouteCheckResult, mode: output::Mode) {
    if mode.is_json() {
        println!("{}", serde_json::to_string(result).unwrap_or_default());
    } else {
        println!("{}", result.summary);
    }
}
