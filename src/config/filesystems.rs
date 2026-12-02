use laravel::config::filesystems::{LocalDisk, S3Disk};
use laravel::config::{Config, Env};

use crate::http::middleware::redirects::LegacyAssets;

pub fn configure(config: &mut Config, env: &Env) {
    let origin = env
        .get::<String>("OBJECT_STORAGE_URL")
        .filter(|value| !value.is_empty());
    // Older Rust deployments enabled asset redirects with the URL alone.
    let enabled = env
        .get("ASSETS_ON_OBJECT_STORAGE")
        .unwrap_or(origin.is_some());
    let attached = config.filesystems.disks.contains_key("object-storage");
    let bucket_configured = attached
        || env
            .get::<String>("OBJECT_STORAGE_BUCKET")
            .is_some_and(|bucket| !bucket.is_empty());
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
        )
        .credentials(
            env.get::<String>(&format!("{prefix}_ACCESS_KEY_ID"))
                .unwrap_or_default(),
            env.get::<String>(&format!("{prefix}_SECRET_ACCESS_KEY"))
                .unwrap_or_default(),
        );
        disk.endpoint = env
            .get::<String>(&format!("{prefix}_ENDPOINT"))
            .filter(|value| !value.is_empty());
        if name == "object-storage" {
            disk.public_url.clone_from(&origin);
        }
        config.filesystems.add_disk(name, disk);
    }
    for (name, root) in [
        ("uploads", "public/uploads"),
        ("admin-uploads", "storage/admin-uploads"),
        ("avatars", "storage/avatars"),
        ("fonts", "public/fonts"),
    ] {
        if !config.filesystems.disks.contains_key(name) {
            config.filesystems.add_disk(
                name,
                LocalDisk::new(root).mount(format!("/{name}")).public(),
            );
        }
    }
    config.set(LegacyAssets {
        origin: enabled.then_some(origin).flatten(),
        enabled,
        bucket_configured,
    });
}
