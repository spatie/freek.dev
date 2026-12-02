use laravel::config::{Config, Env, filesystems::S3Disk};

pub fn configure(config: &mut Config, env: &Env) {
    for (name, prefix) in [
        ("object-storage", "OBJECT_STORAGE"),
        ("backups", "BACKUP_STORAGE"),
    ] {
        if config.filesystems.disks.contains_key(name) {
            continue;
        }
        let Some(bucket) = env
            .get::<String>(&format!("{prefix}_BUCKET"))
            .filter(|bucket| !bucket.is_empty())
        else {
            continue;
        };
        let mut disk = S3Disk::new(
            bucket,
            env.get::<String>(&format!("{prefix}_REGION"))
                .unwrap_or_else(|| "auto".into()),
        );
        disk.endpoint = env.get(&format!("{prefix}_ENDPOINT"));
        disk = disk.credentials(
            env.get::<String>(&format!("{prefix}_ACCESS_KEY_ID"))
                .unwrap_or_default(),
            env.get::<String>(&format!("{prefix}_SECRET_ACCESS_KEY"))
                .unwrap_or_default(),
        );
        config.filesystems.add_disk(name, disk);
    }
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
