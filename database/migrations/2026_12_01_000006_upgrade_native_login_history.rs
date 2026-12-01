use laravel::db::AnyConnection;

pub async fn migrate(connection: &AnyConnection) -> laravel::Result<()> {
    if connection.schema().has_table("suspicious_login_attempts").await?
        && !connection
            .schema()
            .has_column("suspicious_login_attempts", "observed_at")
            .await?
    {
        // Old trust decisions and reason enums cannot be interpreted as the new risk model.
        connection
            .schema()
            .rename("suspicious_login_attempts", "suspicious_login_attempts_v1")
            .await?;
    }
    if !connection.schema().has_table("suspicious_login_attempts").await? {
        let mut transaction = connection.begin().await?;
        spatie_suspicious_login::migrate(&mut transaction).await?;
        transaction.commit().await?;
    }
    Ok(())
}
