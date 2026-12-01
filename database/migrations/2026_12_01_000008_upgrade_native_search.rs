pub async fn migrate(connection: &laravel::db::AnyConnection) -> laravel::Result<()> {
    spatie_site_search::SiteSearch::new(connection.clone(), "freek")?
        .migrate()
        .await?;
    Ok(())
}
