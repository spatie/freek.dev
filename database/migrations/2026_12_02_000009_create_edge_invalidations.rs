use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if !tx.schema().has_table("rust_edge_invalidations").await? {
        tx.schema()
            .create("rust_edge_invalidations", |table| {
                table.string("target").primary();
                table.big_integer("generation");
                table.big_integer("purged_generation");
                table.big_integer("available_at");
                table.string("owner").nullable();
            })
            .await?;
    }
    Ok(())
}
