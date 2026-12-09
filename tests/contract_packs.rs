//! Every contract pack under `examples/packs/` is checked with the real
//! `contractgate test` binary: the synthetic pass sample exits 0, and the
//! synthetic fail sample exits 1 with a missing field and a type mismatch.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn packs_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("packs")
}

#[test]
fn every_pack_passes_and_fails() {
    let dir = packs_dir();
    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().join("contract.yaml").is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();

    assert!(
        names.len() >= 6,
        "expected at least 6 packs, found {}: {names:?}",
        names.len()
    );
    for required in [
        "appraisal-review-events",
        "healthcare-prior-auth",
        "hubspot-contacts",
        "shopify-orders",
        "stripe-charges",
        "stripe-customers",
    ] {
        assert!(
            names.iter().any(|name| name == required),
            "missing pack {required} in {names:?}"
        );
    }

    let bin = env!("CARGO_BIN_EXE_contractgate");
    for name in &names {
        let pack = dir.join(name);
        let contract = pack.join("contract.yaml");
        let pass = pack.join("pass.json");
        let fail = pack.join("fail.json");

        let pass_out = Command::new(bin)
            .args(["test", "--contract"])
            .arg(&contract)
            .arg("--data")
            .arg(&pass)
            .output()
            .unwrap_or_else(|e| panic!("{name} pass: {e}"));
        let pass_stdout = String::from_utf8_lossy(&pass_out.stdout);
        assert_eq!(
            pass_out.status.code(),
            Some(0),
            "{name} pass exited {:?}\n{pass_stdout}{}",
            pass_out.status.code(),
            String::from_utf8_lossy(&pass_out.stderr)
        );
        assert!(
            pass_stdout.contains("FAIL  0"),
            "{name} pass stdout missing FAIL  0:\n{pass_stdout}"
        );

        let fail_out = Command::new(bin)
            .args(["test", "--contract"])
            .arg(&contract)
            .arg("--data")
            .arg(&fail)
            .output()
            .unwrap_or_else(|e| panic!("{name} fail: {e}"));
        let combined = format!(
            "{}{}",
            String::from_utf8_lossy(&fail_out.stdout),
            String::from_utf8_lossy(&fail_out.stderr)
        );
        assert_eq!(
            fail_out.status.code(),
            Some(1),
            "{name} fail exited {:?}\n{combined}",
            fail_out.status.code()
        );
        assert!(
            combined.contains("records failed"),
            "{name} fail output does not show a failed record:\n{combined}"
        );
        assert!(
            combined.contains("missing_required_field"),
            "{name} fail output missing missing_required_field:\n{combined}"
        );
        assert!(
            combined.contains("type_mismatch"),
            "{name} fail output missing type_mismatch:\n{combined}"
        );
    }
}
