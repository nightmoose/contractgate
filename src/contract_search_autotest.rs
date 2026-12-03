#![cfg(test)]

use crate::contract_search_index::auto_index_delete;

#[test]
fn auto_index_delete_is_fail_open_when_disabled() {
    // No database needed: disabled path returns immediately.
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        auto_index_delete(
            &sqlx::postgres::PgPoolOptions::new()
                .connect_lazy("postgres://invalid")
                .expect("lazy pool"),
            false,
            false,
            uuid::Uuid::new_v4(),
        )
        .await;
    });
}
