//! Indexing helpers shared by manual reindex and auto-index hooks.

use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::contract::Contract;
use crate::contract_search_embed::{active_embedding_algo, embed_text, vector_literal};
use crate::error::AppResult;

/// Parse `yaml_content` with the real `Contract` deserializer and re-emit it
/// as the same JSON shape `contract_versions.parsed_json` holds. `None` on
/// any parse failure, matching the tolerant `parsed_json`-is-absent handling
/// elsewhere in contract search.
pub fn parsed_json_from_yaml(yaml_content: &str) -> Option<Value> {
    serde_yaml::from_str::<Contract>(yaml_content)
        .ok()
        .and_then(|c| serde_json::to_value(c).ok())
}

fn parsed_json_has_fields(parsed: Option<&Value>) -> bool {
    parsed
        .and_then(|p| p.get("ontology"))
        .and_then(|o| o.get("entities"))
        .and_then(|e| e.as_array())
        .is_some_and(|arr| !arr.is_empty())
}

/// `parsed_json` when it already carries fields, otherwise a fallback parsed
/// from `yaml_content`. Only the deploy path (`POST /contracts/deploy`)
/// fills `parsed_json` at write time; the normal create-then-promote flow
/// leaves it NULL, so every consumer of a stable version's fields needs this
/// fallback rather than trusting the column alone.
pub fn effective_parsed_json(parsed_json: Option<&Value>, yaml_content: &str) -> Option<Value> {
    if parsed_json_has_fields(parsed_json) {
        return parsed_json.cloned();
    }
    parsed_json_from_yaml(yaml_content).or_else(|| parsed_json.cloned())
}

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
///
/// `parsed_json` is preferred when it already carries fields; otherwise
/// `yaml_content` is parsed with the real `Contract` deserializer so a
/// stable version promoted through the normal (non-deploy) flow, whose
/// `parsed_json` column is NULL, still gets accurate field names.
#[allow(clippy::too_many_arguments)]
pub async fn upsert_contract_embedding(
    pool: &PgPool,
    org_id: Uuid,
    contract_id: Uuid,
    version_id: Uuid,
    name: &str,
    description: Option<&str>,
    parsed_json: Option<&Value>,
    yaml_content: &str,
) -> AppResult<()> {
    let effective = effective_parsed_json(parsed_json, yaml_content);
    let field_names = field_names_from_parsed(effective.as_ref());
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
    yaml_content: &str,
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
        yaml_content,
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

    const SAMPLE_YAML: &str = r#"
version: "1.0"
name: "sample"
ontology:
  entities:
    - name: user_id
      type: string
      required: true
    - name: amount
      type: integer
      required: true
"#;

    #[test]
    fn fallback_parses_fields_from_yaml_when_parsed_json_is_null() {
        let effective = effective_parsed_json(None, SAMPLE_YAML);
        let names = field_names_from_parsed(effective.as_ref());
        assert_eq!(names, vec!["user_id".to_string(), "amount".to_string()]);
    }

    #[test]
    fn parsed_json_preferred_when_it_already_has_fields() {
        let parsed = serde_json::json!({
            "ontology": {"entities": [{"name": "from_column", "type": "string"}]}
        });
        let effective = effective_parsed_json(Some(&parsed), SAMPLE_YAML);
        let names = field_names_from_parsed(effective.as_ref());
        assert_eq!(names, vec!["from_column".to_string()]);
    }

    #[test]
    fn malformed_yaml_yields_no_fields_without_panic() {
        let effective = effective_parsed_json(None, "not: valid: yaml: [[[");
        assert!(field_names_from_parsed(effective.as_ref()).is_empty());
    }
}
