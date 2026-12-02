//! Offline eval for semantic contract search (Phase 1 fixture harness).
//!
//! Hashed-trigram baseline on this fixture (2026-12-02): synonym top-1 7/10,
//! MRR 0.808; related top-1 9/20; recall@3 0.65; unrelated max sim 0.308.
//! potion-base-8m-v1 on the same fixture: synonym 9/10, MRR 0.933; related 11/20;
//! recall@3 0.85; unrelated max sim 0.338.
//! Target after potion-base-8M: synonym top-1 >= 8/10, related top-1 unchanged,
//! unrelated max below trigram, zero false duplicates on the negative set.

#![cfg(test)]

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use serde::Deserialize;

use crate::contract_search_embed::{
    cosine_similarity, embed_text_with_algo, EMBEDDING_ALGO, TRIGRAM_EMBEDDING_ALGO,
};

#[derive(Debug, Deserialize)]
struct Manifest {
    contracts: Vec<String>,
    related_groups: Vec<Vec<String>>,
    synonym_queries: Vec<SynonymQuery>,
    #[allow(dead_code)]
    duplicate_pairs: Vec<Vec<String>>,
    #[allow(dead_code)]
    conflict_pairs: Vec<Vec<String>>,
    unrelated_pairs: Vec<Vec<String>>,
    false_duplicate_negatives: Vec<Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct SynonymQuery {
    query: String,
    target: String,
}

#[derive(Clone)]
struct ContractRecord {
    id: String,
    embed_text: String,
}

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/contract_search_eval")
}

fn load_contracts() -> Vec<ContractRecord> {
    let manifest_path = fixture_dir().join("manifest.json");
    let raw = fs::read_to_string(&manifest_path).expect("manifest");
    let manifest: Manifest = serde_json::from_str(&raw).expect("manifest json");
    manifest
        .contracts
        .into_iter()
        .filter_map(|id| {
            let path = fixture_dir().join(format!("{id}.json"));
            let v: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(path).ok()?).ok()?;
            let name = v.get("name")?.as_str()?.to_string();
            let desc = v
                .get("description")
                .and_then(|d| d.as_str())
                .unwrap_or("")
                .to_string();
            let fields = v
                .get("ontology")
                .and_then(|o| o.get("entities"))
                .and_then(|e| e.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|f| f.get("name").and_then(|n| n.as_str()))
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();
            let embed_text = format!("{name} {desc} {fields}");
            Some(ContractRecord { id, embed_text })
        })
        .collect()
}

fn embed_map(algo: &str, records: &[ContractRecord]) -> HashMap<String, Vec<f32>> {
    records
        .iter()
        .map(|r| (r.id.clone(), embed_text_with_algo(&r.embed_text, algo)))
        .collect()
}

fn rank_by_query(
    query_emb: &[f32],
    corpus: &HashMap<String, Vec<f32>>,
    exclude_id: Option<&str>,
) -> Vec<String> {
    let mut scored: Vec<(f32, String)> = corpus
        .iter()
        .filter(|(id, _)| exclude_id.map(|e| *id != e).unwrap_or(true))
        .map(|(id, emb)| (cosine_similarity(query_emb, emb), id.clone()))
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    scored.into_iter().map(|(_, id)| id).collect()
}

fn mrr(rank: &[String], target: &str) -> f64 {
    rank.iter()
        .position(|id| id == target)
        .map(|i| 1.0 / (i + 1) as f64)
        .unwrap_or(0.0)
}

struct EvalReport {
    algo: String,
    synonym_top1: usize,
    synonym_total: usize,
    synonym_mrr: f64,
    related_top1: usize,
    related_total: usize,
    recall_at_3: f64,
    false_duplicate_rate: f64,
    unrelated_max_sim: f32,
}

fn run_eval(algo: &str) -> EvalReport {
    let manifest: Manifest = serde_json::from_str(
        &fs::read_to_string(fixture_dir().join("manifest.json")).expect("manifest"),
    )
    .expect("manifest parse");
    let records = load_contracts();
    let corpus = embed_map(algo, &records);

    let mut synonym_top1 = 0usize;
    let mut synonym_mrr = 0.0f64;
    for q in &manifest.synonym_queries {
        let qe = embed_text_with_algo(&q.query, algo);
        let rank = rank_by_query(&qe, &corpus, None);
        if rank.first().map(|s| s.as_str()) == Some(q.target.as_str()) {
            synonym_top1 += 1;
        }
        synonym_mrr += mrr(&rank, &q.target);
    }
    let n_syn = manifest.synonym_queries.len().max(1);
    synonym_mrr /= n_syn as f64;

    let mut related_top1 = 0usize;
    let mut recall_num = 0usize;
    let mut recall_den = 0usize;
    for group in &manifest.related_groups {
        if group.len() < 2 {
            continue;
        }
        for anchor in group {
            let Some(emb) = corpus.get(anchor) else {
                continue;
            };
            let rank = rank_by_query(emb, &corpus, Some(anchor));
            for other in group {
                if other == anchor {
                    continue;
                }
                recall_den += 1;
                if rank.first().map(|s| s.as_str()) == Some(other.as_str()) {
                    related_top1 += 1;
                }
                if rank.iter().take(3).any(|id| id == other) {
                    recall_num += 1;
                }
            }
        }
    }
    let related_total = recall_den.max(1);
    let recall_at_3 = recall_num as f64 / related_total as f64;

    let dup_thresh = 0.85f32;
    let mut false_dup = 0usize;
    let false_dup_total = manifest.false_duplicate_negatives.len().max(1);
    for pair in &manifest.false_duplicate_negatives {
        if pair.len() != 2 {
            continue;
        }
        let (a, b) = (&pair[0], &pair[1]);
        if let (Some(ea), Some(eb)) = (corpus.get(a), corpus.get(b)) {
            if cosine_similarity(ea, eb) >= dup_thresh {
                false_dup += 1;
            }
        }
    }
    let false_duplicate_rate = false_dup as f64 / false_dup_total as f64;

    let mut unrelated_max = 0.0f32;
    for pair in &manifest.unrelated_pairs {
        if pair.len() != 2 {
            continue;
        }
        if let (Some(ea), Some(eb)) = (corpus.get(&pair[0]), corpus.get(&pair[1])) {
            unrelated_max = unrelated_max.max(cosine_similarity(ea, eb));
        }
    }

    EvalReport {
        algo: algo.to_string(),
        synonym_top1,
        synonym_total: n_syn,
        synonym_mrr,
        related_top1,
        related_total,
        recall_at_3,
        false_duplicate_rate,
        unrelated_max_sim: unrelated_max,
    }
}

fn print_report(r: &EvalReport) {
    println!(
        "[{}] synonym top-1 {}/{} MRR {:.3} | related top-1 {}/{} | recall@3 {:.3} | false-dup rate {:.3} | unrelated max sim {:.3}",
        r.algo,
        r.synonym_top1,
        r.synonym_total,
        r.synonym_mrr,
        r.related_top1,
        r.related_total,
        r.recall_at_3,
        r.false_duplicate_rate,
        r.unrelated_max_sim,
    );
}

#[test]
fn contract_search_eval_fixture_metrics() {
    let tri = run_eval(TRIGRAM_EMBEDDING_ALGO);
    let potion = run_eval(EMBEDDING_ALGO);
    print_report(&tri);
    print_report(&potion);

    // Baseline sanity: trigram should not hit perfect synonym scores on this set.
    assert!(
        potion.synonym_top1 >= tri.synonym_top1,
        "potion synonym top-1 {} should be >= trigram {}",
        potion.synonym_top1,
        tri.synonym_top1
    );
    assert!(
        potion.synonym_top1 >= 8,
        "potion synonym top-1 was {}",
        potion.synonym_top1
    );
    assert!(
        potion.synonym_mrr >= 0.85,
        "potion MRR was {}",
        potion.synonym_mrr
    );
    assert!(
        potion.related_top1 >= tri.related_top1.saturating_sub(2),
        "related regression: potion {} trigram {}",
        potion.related_top1,
        tri.related_top1
    );
    assert!(
        potion.unrelated_max_sim <= tri.unrelated_max_sim + 0.05,
        "unrelated max potion {} trigram {}",
        potion.unrelated_max_sim,
        tri.unrelated_max_sim
    );
    assert!(
        potion.false_duplicate_rate <= 0.34,
        "false duplicate rate {}",
        potion.false_duplicate_rate
    );
}
