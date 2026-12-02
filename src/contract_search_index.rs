//! Indexing helpers shared by manual reindex and auto-index hooks.

use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::contract_search_embed::{active_embedding_algo, embed_text, vector_literal};
use crate::error::AppResult;

/// Build the embedding payload from contract metadata and field names.
pub fn embedding_source_text(
    name: &str,
    description: Option<&str>,
    field_names: &[String],
) -> String {
    format!(
        "{} {} {}",
        name,
        description.unwrap_or(""),
        field_names.join(" ")
    )
}

/// Upsert one contract's search row. Failures bubble to the caller.
pub async fn upsert_contract_embedding(
    pool: &PgPool,
    org_id: Uuid,
    contract_id: Uuid,
    version_id: Uuid,
    name: &str,
    description: Option<&str>,
    parsed_json: Option<&Value>,
) -> AppResult<()> {
    let field_names = field_names_from_parsed(parsed_json);
    let text = embedding_source_text(name, description, &field_names);
    let literal = vector_literal(&embed_text(&text));
    let algo = active_embedding_algo();
    sqlx::query(
        "INSERT INTO contract_search_embeddings
            (org_id, contract_id, contract_version_id, embedding, field_names, embedding_algo, indexed_at)
         VALUES ($1, $2, $3, $4::vector, $5, $6, now())
         ON CONFLICT (contract_id) DO UPDATE SET
            org_id = EXCLUDED.org_id,
            contract_version_id = EXCLUDED.contract_version_id,
            embedding = EXCLUDED.embedding,
            field_names = EXCLUDED.field_names,
            embedding_algo = EXCLUDED.embedding_algo,
            indexed_at = now()",
    )
    .bind(org_id)
    .bind(contract_id)
    .bind(version_id)
    .bind(&literal)
    .bind(&field_names)
    .bind(algo)
    .execute(pool)
    .await?;
    Ok(())
}

/// Remove the embedding row when a contract is soft-deleted. Idempotent.
pub async fn delete_contract_embedding(pool: &PgPool, contract_id: Uuid) -> AppResult<()> {
    sqlx::query("DELETE FROM contract_search_embeddings WHERE contract_id = $1")
        .bind(contract_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Delete rows for soft-deleted or missing contracts in an org.
pub async fn delete_stale_embedding_rows(pool: &PgPool, org_id: Uuid) -> AppResult<u64> {
    let r = sqlx::query(
        "DELETE FROM contract_search_embeddings e
         WHERE e.org_id = $1
           AND NOT EXISTS (
             SELECT 1 FROM contracts c
             WHERE c.id = e.contract_id AND c.org_id = $1 AND c.deleted_at IS NULL
           )",
    )
    .bind(org_id)
    .execute(pool)
    .await?;
    Ok(r.rows_affected())
}

/// Auto-index after promote. Inline fail-open: warnings only.
#[allow(clippy::too_many_arguments)]
pub async fn auto_index_promoted(
    pool: &PgPool,
    enabled: bool,
    schema_ready: bool,
    org_id: Uuid,
    contract_id: Uuid,
    version_id: Uuid,
    name: &str,
    description: Option<&str>,
    parsed_json: Option<&Value>,
) {
    if !enabled || !schema_ready {
        return;
    }
    if let Err(err) = upsert_contract_embedding(
        pool,
        org_id,
        contract_id,
        version_id,
        name,
        description,
        parsed_json,
    )
    .await
    {
        tracing::warn!(%err, %contract_id, "contract search auto-index skipped");
    }
}

/// Remove embedding on delete. Fail-open.
pub async fn auto_index_delete(
    pool: &PgPool,
    enabled: bool,
    schema_ready: bool,
    contract_id: Uuid,
) {
    if !enabled || !schema_ready {
        return;
    }
    if let Err(err) = delete_contract_embedding(pool, contract_id).await {
        tracing::warn!(%err, %contract_id, "contract search embedding row not removed");
    }
}

fn field_names_from_parsed(parsed: Option<&Value>) -> Vec<String> {
    parsed
        .and_then(|p| p.get("ontology"))
        .and_then(|o| o.get("entities"))
        .and_then(|e| e.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|f| f.get("name").and_then(|n| n.as_str()).map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedding_source_joins_fields() {
        let s = embedding_source_text("n", Some("d"), &["a".into(), "b".into()]);
        assert!(s.contains("a b"));
    }
}
