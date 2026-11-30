pub async fn migrate(_: &laravel::db::AnyConnection) -> laravel::Result<()> {
    laravel::container::resolve::<spatie_schedule_monitor::ScheduleMonitor>()
        .await?
        .migrate()
        .await
}
