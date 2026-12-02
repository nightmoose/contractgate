//! Embedding layer for semantic contract search (RFC-122).
//!
//! Primary path: vendored potion-base-8M Model2Vec static model (MIT, 256 dims).
//! Fallback: deterministic hashed-character-trigram when the model fails to load.

use std::sync::OnceLock;

use model2vec_rs::model::StaticModel;

use crate::contract_search_normalize::normalize_embed_text;

/// Vector width stored in `contract_search_embeddings.embedding` (migration 055).
pub const EMBEDDING_DIM: usize = 256;

/// Primary embedding algorithm tag stored in Postgres.
pub const EMBEDDING_ALGO: &str = "potion-base-8m-v1";

/// Legacy trigram tag (fallback path and eval baselines).
pub const TRIGRAM_EMBEDDING_ALGO: &str = "hashed-trigram-v1";

/// Suggest similarity floor (calibrated on `tests/fixtures/contract_search_eval`).
/// Hashed-trigram unrelated pairs often sit near 0.33; potion-base-8M unrelated
/// probe peaks near 0.13. Weak neighbors below this bar are not close matches.
pub const SUGGEST_SIMILARITY_FLOOR: f64 = 0.40;

static POTION: OnceLock<Option<StaticModel>> = OnceLock::new();
static TRIGRAM_FALLBACK_LOGGED: OnceLock<()> = OnceLock::new();

fn potion_model() -> Option<&'static StaticModel> {
    POTION
        .get_or_init(|| {
            match StaticModel::from_bytes(
                include_bytes!("../models/potion-base-8M/tokenizer.json"),
                include_bytes!("../models/potion-base-8M/model.safetensors"),
                include_bytes!("../models/potion-base-8M/config.json"),
                None,
            ) {
                Ok(model) => Some(model),
                Err(err) => {
                    tracing::warn!(
                        %err,
                        "contract search: potion-base-8M failed to load; using hashed-trigram fallback"
                    );
                    None
                }
            }
        })
        .as_ref()
}

/// Active algorithm tag for new embeddings and query filters.
pub fn active_embedding_algo() -> &'static str {
    if potion_model().is_some() {
        EMBEDDING_ALGO
    } else {
        TRIGRAM_EMBEDDING_ALGO
    }
}

/// Embed free text into a fixed-size, L2-normalized vector.
pub fn embed_text(text: &str) -> Vec<f32> {
    let prepared = normalize_embed_text(text);
    if let Some(model) = potion_model() {
        return model.encode_single(&prepared);
    }
    if TRIGRAM_FALLBACK_LOGGED.set(()).is_ok() {
        tracing::warn!("contract search embedder is using hashed-trigram fallback");
    }
    embed_trigram(&prepared)
}

/// Embed with an explicit algorithm (eval baseline). Does not select by runtime load state.
#[cfg_attr(not(test), allow(dead_code))]
pub fn embed_text_with_algo(text: &str, algo: &str) -> Vec<f32> {
    let prepared = normalize_embed_text(text);
    if algo == TRIGRAM_EMBEDDING_ALGO {
        embed_trigram(&prepared)
    } else if algo == EMBEDDING_ALGO {
        potion_model()
            .map(|m| m.encode_single(&prepared))
            .unwrap_or_else(|| embed_trigram(&prepared))
    } else {
        embed_trigram(&prepared)
    }
}

fn embed_trigram(text: &str) -> Vec<f32> {
    let normalized = trigram_normalize(text);
    let mut v = vec![0f32; EMBEDDING_DIM];
    if normalized.is_empty() {
        return v;
    }
    for gram in char_trigrams(&normalized) {
        let h = fnv1a(gram.as_bytes());
        let idx = (h % EMBEDDING_DIM as u64) as usize;
        let sign = if (h >> 1) & 1 == 0 { 1.0 } else { -1.0 };
        v[idx] += sign;
    }
    l2_normalize(&mut v);
    v
}

fn trigram_normalize(s: &str) -> String {
    let folded: String = s
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn char_trigrams(s: &str) -> Vec<String> {
    let padded = format!("  {s}  ");
    let chars: Vec<char> = padded.chars().collect();
    if chars.len() < 3 {
        return vec![padded];
    }
    (0..=chars.len() - 3)
        .map(|i| chars[i..i + 3].iter().collect())
        .collect()
}

fn fnv1a(bytes: &[u8]) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf29ce484222325;
    const FNV_PRIME: u64 = 0x100000001b3;
    let mut hash = FNV_OFFSET;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

fn l2_normalize(v: &mut [f32]) {
    let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        for x in v.iter_mut() {
            *x /= norm;
        }
    }
}

/// Render a vector as a pgvector text literal for `$n::vector` binding.
pub fn vector_literal(v: &[f32]) -> String {
    let mut s = String::with_capacity(v.len() * 8 + 2);
    s.push('[');
    for (i, x) in v.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!("{x:.6}"));
    }
    s.push(']');
    s
}

/// Cosine similarity between two L2-normalized vectors (dot product).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn potion_loads_and_vectors_are_unit_length() {
        let v = embed_text("user signup email user id created at plan");
        let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-4, "norm was {norm}");
    }

    #[test]
    fn same_text_embeds_identically() {
        let a = embed_text("user_signup_event email user_id created_at");
        let b = embed_text("user_signup_event email user_id created_at");
        assert_eq!(a, b);
    }

    #[test]
    fn similar_contracts_score_higher_than_unrelated_ones() {
        let target = embed_text("user_signup email user_id created_at plan");
        let near = embed_text("user_signup_event email user_id signup_at plan_name");
        let far = embed_text("weather_station temperature humidity pressure sensor_id");
        let sim_near = cosine_similarity(&target, &near);
        let sim_far = cosine_similarity(&target, &far);
        assert!(
            sim_near > sim_far,
            "expected near ({sim_near}) > far ({sim_far})"
        );
    }

    #[test]
    fn vector_literal_round_trips_values() {
        let v = vec![0.5_f32, -0.25, 0.0];
        assert_eq!(vector_literal(&v), "[0.500000,-0.250000,0.000000]");
    }
}
