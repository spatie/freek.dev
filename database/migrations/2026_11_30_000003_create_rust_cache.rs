use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if !tx.schema().has_table("rust_cache").await? {
        tx.schema()
            .create("rust_cache", |table| {
                table.string("key").primary();
                table.medium_text("value");
                table.timestamp("expiration").index();
            })
            .await?;
    }
    if !tx.schema().has_table("rust_cache_locks").await? {
        tx.schema()
            .create("rust_cache_locks", |table| {
                table.string("key").primary();
                table.string("owner");
                table.timestamp("expiration").index();
            })
            .await?;
    }
    Ok(())
}
