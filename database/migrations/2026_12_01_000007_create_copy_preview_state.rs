use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if !tx.schema().has_table("rust_copy_preview_state").await? {
        tx.schema()
            .create("rust_copy_preview_state", |table| {
                table.integer("id").primary();
                table.boolean("ready");
            })
            .await?;
        tx.query("INSERT INTO rust_copy_preview_state (id, ready) VALUES (1, FALSE)")
            .insert()
            .await?;
    }
    if !tx.schema().has_table("rust_copy_transfers").await? {
        tx.schema()
            .create("rust_copy_transfers", |table| {
                table.string("id").primary();
            })
            .await?;
    }
    Ok(())
}
