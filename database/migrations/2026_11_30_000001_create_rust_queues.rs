use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if !tx.schema().has_table("rust_jobs").await? {
        tx.schema()
            .create("rust_jobs", |table| {
                table.id();
                table.string("queue").index();
                table.long_text("payload");
                table.integer("attempts").default(0);
                table.timestamp("reserved_at").nullable();
                table.timestamp("available_at");
                table.timestamp("created_at");
            })
            .await?;
    }
    if !tx.schema().has_table("rust_failed_jobs").await? {
        tx.schema()
            .create("rust_failed_jobs", |table| {
                table.id();
                table.string("job_id").length(36).unique();
                table.string("connection");
                table.string("queue");
                table.long_text("payload");
                table.long_text("error");
                table.timestamp("failed_at");
                table.index(["connection", "queue", "failed_at"]);
            })
            .await?;
    }
    if !tx.schema().has_table("rust_job_batches").await? {
        tx.schema()
            .create("rust_job_batches", |table| {
                table.string("id").length(36).primary();
                table.string("name").nullable();
                table.integer("total_jobs");
                table.integer("pending_jobs");
                table.integer("failed_jobs");
                table.long_text("options");
                table.timestamp("created_at");
                table.timestamp("cancelled_at").nullable();
                table.timestamp("finished_at").nullable();
            })
            .await?;
    }
    if !tx.schema().has_table("rust_job_batch_jobs").await? {
        tx.schema()
            .create("rust_job_batch_jobs", |table| {
                table.string("batch_id").length(36);
                table.string("job_id").length(36);
                table.string("status").length(16);
                table.primary(["batch_id", "job_id"]);
            })
            .await?;
    }
    Ok(())
}
