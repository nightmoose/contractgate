//! Deterministic prototype embedding for semantic contract search (RFC-122).
//!
//! This is not a hosted model and makes no network or paid-API call. Text
//! is lowercased, split into character trigrams, and each trigram is hashed
//! (FNV-1a) into one of [`EMBEDDING_DIM`] signed buckets (the "hashing
//! trick" used by lightweight bag-of-features text classifiers when no
//! trained embedding model is available). The resulting vector is
//! L2-normalized, so a dot product between two vectors is their cosine
//! similarity.
//!
//! Same input text always produces the same vector (`fnv1a` and the bucket
//! math are pure integer/float arithmetic with no randomness or platform
//! dependence), so results are reproducible across runs and hosts.
//! Relatedness measured this way is lexical overlap, not learned semantics.
//! It is a prototype signal for finding related/duplicate/conflicting
//! contracts, not a replacement for a trained sentence embedding model.

/// Vector width stored in `contract_search_embeddings.embedding` (migration
/// 055). Changing this requires a matching schema change.
pub const EMBEDDING_DIM: usize = 256;

/// Tag stored alongside each embedding so a future algorithm change can be
/// detected and the org's index rebuilt via `POST /contracts/search/reindex`.
pub const EMBEDDING_ALGO: &str = "hashed-trigram-v1";

/// Embed free text into a fixed-size, L2-normalized vector.
pub fn embed_text(text: &str) -> Vec<f32> {
    let normalized = normalize(text);
    let mut v = vec![0f32; EMBEDDING_DIM];
    if normalized.is_empty() {
        return v;
    }
    for gram in char_trigrams(&normalized) {
        let h = fnv1a(gram.as_bytes());
        let idx = (h % EMBEDDING_DIM as u64) as usize;
        // One extra hash bit decides the sign, which de-biases hash
        // collisions (two different trigrams landing in the same bucket
        // are less likely to always reinforce each other).
        let sign = if (h >> 1) & 1 == 0 { 1.0 } else { -1.0 };
        v[idx] += sign;
    }
    l2_normalize(&mut v);
    v
}

/// Lowercase, fold runs of non-alphanumeric characters to single spaces,
/// and trim. Keeps the trigram alphabet small and ignores punctuation noise.
fn normalize(s: &str) -> String {
    let folded: String = s
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Character trigrams over the space-padded string, so short words (and
/// the first/last letters of longer ones) still produce a trigram.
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

/// FNV-1a: simple, dependency-free, and deterministic across platforms.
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

/// Render a vector as a pgvector text literal, e.g. `[0.1,-0.2,0.0]`, for
/// binding into a query with an explicit `$n::vector` cast. Avoids pulling
/// in a separate pgvector Rust crate just to encode the wire format.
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Cosine similarity between two equal-length vectors. For the
    /// L2-normalized vectors this module produces, that is just the dot
    /// product. Production similarity ranking happens in Postgres via
    /// pgvector's `<=>` operator (see `src/contract_search.rs`); this is a
    /// test-only equivalent for asserting relative ordering in Rust.
    fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
    }

    #[test]
    fn same_text_embeds_identically() {
        let a = embed_text("user_signup_event email user_id created_at");
        let b = embed_text("user_signup_event email user_id created_at");
        assert_eq!(a, b);
    }

    #[test]
    fn different_text_embeds_differently() {
        let a = embed_text("user_signup_event email user_id created_at");
        let b = embed_text("weather_station temperature humidity pressure");
        assert_ne!(a, b);
    }

    #[test]
    fn vectors_are_unit_length() {
        let v = embed_text("some contract name and description text");
        let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-5, "norm was {norm}");
    }

    #[test]
    fn empty_text_is_the_zero_vector() {
        let v = embed_text("   ");
        assert!(v.iter().all(|x| *x == 0.0));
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
