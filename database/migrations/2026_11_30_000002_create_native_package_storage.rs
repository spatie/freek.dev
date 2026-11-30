use laravel::db::AnyConnection;

pub async fn migrate(connection: &AnyConnection) -> laravel::Result<()> {
    if !connection
        .schema()
        .has_table("suspicious_login_attempts")
        .await?
    {
        let mut transaction = connection.begin().await?;
        spatie_suspicious_login::migrate(&mut transaction).await?;
        transaction.commit().await?;
    }
    spatie_site_search::SiteSearch::new(connection.clone(), "freek")?
        .migrate()
        .await?;
    Ok(())
}
