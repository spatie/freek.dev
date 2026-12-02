use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if !tx.schema().has_table("rust_post_image_requests").await? {
        tx.schema()
            .create("rust_post_image_requests", |table| {
                table.big_integer("post_id").primary();
                table.big_integer("generation");
                table.big_integer("completed_generation");
                table.big_integer("available_at");
                table.string("owner").nullable();
            })
            .await?;
    }
    Ok(())
}
