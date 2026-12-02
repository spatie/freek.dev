use laravel::{console::Console, container::Inject};
use spatie_schedule_monitor::ScheduleMonitor;
use spatie_suspicious_login::SuspiciousLogin;

/// Prune expired login attempts and schedule-monitor logs using their retention policies.
#[laravel::console::command("app:prune")]
pub async fn prune(
    console: &mut Console,
    login: Inject<SuspiciousLogin>,
    monitor: Inject<ScheduleMonitor>,
) -> laravel::Result<()> {
    crate::preview::copy_preview::require_writable()?;
    let attempts = login.prune().await?;
    let logs = monitor
        .prune(
            laravel::config()
                .section::<spatie_schedule_monitor::Config>()
                .retention_days,
        )
        .await?;
    console.info(format!(
        "Pruned {attempts} login attempts and {logs} schedule logs."
    ));
    Ok(())
}
