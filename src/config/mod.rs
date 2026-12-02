mod cache;
mod maintenance;
mod queue;
pub mod services;
mod session;

use laravel::config::{Config, Env};

pub fn configure(config: &mut Config, env: &Env) {
    session::configure(config);
    cache::configure(config);
    queue::configure(config);
    if !config.filesystems.disks.contains_key("avatars") {
        config.filesystems.add_disk(
            "avatars",
            laravel::config::filesystems::LocalDisk::new("storage/avatars")
                .mount("/avatars")
                .public(),
        );
    }
    services::configure(config, env);
    maintenance::configure(config, env);
    crate::preview::copy_preview::configure(config, env);
}
