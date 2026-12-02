use laravel::config::{Config, Env};

pub fn configure(config: &mut Config, env: &Env) {
    let backup = config.section_mut::<spatie_backup::Config>();
    backup.backup.timezone = "Europe/Brussels".into();
    backup.backup.source.files.exclude = vec![
        "vendor".into(),
        "node_modules".into(),
        "target".into(),
        ".amp".into(),
        ".git".into(),
    ];
    backup.backup.destination.disks = env
        .get::<String>("BACKUP_DISKS")
        .unwrap_or_else(|| "local".into())
        .split(',')
        .map(|disk| disk.trim().to_owned())
        .collect();
    backup.monitor_backups[0].disks = backup.backup.destination.disks.clone();
    for channels in backup.notifications.notifications.values_mut() {
        channels.clear();
    }
}
