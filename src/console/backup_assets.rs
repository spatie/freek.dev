use std::collections::HashMap;

use laravel::{console::Console, storage, stream::TryStreamExt};

/// Copy new and changed object-storage assets to backups, never deleting files.
#[laravel::console::command("app:backup-assets")]
pub async fn backup_assets(console: &mut Console) -> laravel::Result<u8> {
    crate::preview::copy_preview::require_writable()?;
    let assets = storage::disk("object-storage")?;
    let backups = storage::disk("backups")?;
    let existing = file_sizes(&backups, "assets").await?;
    let files: Vec<_> = file_sizes(&assets, "")
        .await?
        .into_iter()
        .filter(|(path, size)| existing.get(&format!("assets/{path}")) != Some(size))
        .collect();
    console.info(format!("Copying {} files...", files.len()));
    let mut failures = 0;
    for (path, _) in &files {
        console.line(format!("Copying `{path}`..."));
        if let Err(error) = assets
            .copy_to_disk_as(&backups, path, &format!("assets/{path}"))
            .await
        {
            failures += 1;
            console.error(format!("Failed to copy `{path}`: {error}"));
        }
    }
    console.info(format!(
        "Copied {} files, {failures} failed.",
        files.len() - failures
    ));
    Ok(u8::from(failures != 0))
}

async fn file_sizes(
    disk: &storage::Disk,
    directory: &str,
) -> laravel::Result<HashMap<String, u64>> {
    let mut files = disk.all_files(directory);
    let mut sizes = HashMap::new();
    while let Some(path) = files.try_next().await? {
        sizes.insert(path.clone(), disk.size(&path).await?);
    }
    Ok(sizes)
}
