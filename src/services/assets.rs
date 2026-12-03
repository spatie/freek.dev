use laravel::http::{IntoResponse, Response};
use laravel::storage::{Bytes, Disk};

use crate::http::middleware::redirects::LegacyAssets;

pub const DISKS: [(&str, &str); 5] = [
    ("uploads", "uploads"),
    ("admin-uploads", "admin-uploads"),
    ("avatars", "avatars"),
    ("fonts", "fonts"),
    ("public", "storage"),
];

pub struct AssetDisk {
    disk: Disk,
    segment: &'static str,
    remote: bool,
}

pub fn disk(name: &str) -> laravel::Result<AssetDisk> {
    let segment = DISKS
        .iter()
        .find_map(|(disk, segment)| (*disk == name).then_some(*segment))
        .ok_or_else(|| laravel::Error::msg(format!("Unknown asset disk: {name}")))?;
    let remote = laravel::config().section::<LegacyAssets>().enabled;
    Ok(AssetDisk {
        disk: laravel::storage::disk(if remote { "object-storage" } else { name })?,
        segment,
        remote,
    })
}

impl AssetDisk {
    fn key(&self, path: &str) -> String {
        if self.remote {
            format!("{}/{path}", self.segment)
        } else {
            path.into()
        }
    }

    pub async fn url(&self, path: &str) -> laravel::Result<String> {
        if !self.remote {
            return self.disk.url(path).await;
        }
        let config = laravel::config();
        let origin = if self.segment == "fonts" {
            &config.app.url
        } else {
            config
                .section::<LegacyAssets>()
                .origin
                .as_ref()
                .unwrap_or(&config.app.url)
        };
        let mut url = url::Url::parse(origin)?;
        url.path_segments_mut()
            .map_err(|()| laravel::Error::msg("Asset URL must have a host"))?
            .pop_if_empty()
            .push(self.segment)
            .extend(path.split('/'));
        Ok(url.into())
    }

    pub async fn put(&self, path: &str, bytes: Bytes, content_type: &str) -> laravel::Result<()> {
        if !self.remote {
            return self.disk.put(path, bytes).await;
        }
        // Native disks lack upload metadata options; an unsigned Cache-Control header is valid
        // on their presigned PUT requests, without replacing Cloud's signing implementation.
        let upload = self
            .disk
            .temporary_upload_url(&self.key(path), std::time::Duration::from_secs(300))
            .await?;
        let mut request = laravel::http::client::put(upload.url)
            .body(bytes, content_type)
            .header("cache-control", "public, max-age=31536000, immutable");
        for (name, value) in upload.headers.iter() {
            request = request.header(name.as_str(), value.to_str()?);
        }
        request
            .timeout(std::time::Duration::from_secs(60))
            .await?
            .ensure_successful()?;
        Ok(())
    }

    pub fn response(&self, path: &str) -> laravel::Result<Response> {
        Ok(self
            .disk
            .response(&self.key(path))?
            .into_response()
            .with_header("cache-control", "public, max-age=2592000"))
    }
}
