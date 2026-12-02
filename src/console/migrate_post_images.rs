use laravel::{
    console::Console,
    db::{self, col, values},
};

#[path = "../../database/migrations/2026_12_02_000010_create_post_image_requests.rs"]
pub(crate) mod schema;

const MIGRATION: &str = "2026_12_02_000010_create_post_image_requests";

/// Applies only the additive OG request table, never the other pending Rust migrations.
#[laravel::console::command("app:migrate-og-requests")]
pub async fn migrate(console: &mut Console) -> laravel::Result<()> {
    crate::preview::copy_preview::require_writable()?;
    let connection = db::default_connection()?;
    if !connection.schema().has_table("migrations").await? {
        return Err(laravel::Error::msg(
            "An existing migration ledger is required",
        ));
    }
    if db::table("migrations")
        .filter(col("migration").eq(MIGRATION))
        .exists()
        .await?
    {
        console.info("OG request migration already recorded");
        return Ok(());
    }
    let mut transaction = connection.begin().await?;
    schema::migrate(&mut transaction).await?;
    transaction.commit().await?;
    // MySQL DDL commits implicitly; rerunning after an interruption safely adopts the table.
    let batch = db::table("migrations")
        .order_by(col("batch").desc())
        .select(["batch"])
        .first::<(i64,)>()
        .await?
        .map_or(1, |(batch,)| batch + 1);
    db::table("migrations")
        .insert(values! { migration: MIGRATION, batch: batch })
        .await?;
    console.info("Applied only the OG request migration");
    Ok(())
}
