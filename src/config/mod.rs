mod cache;
mod filesystems;
mod maintenance;
mod queue;
pub mod services;
mod session;

use laravel::config::{Config, Env};

pub fn configure(config: &mut Config, env: &Env) {
    filesystems::configure(config, env);
    session::configure(config);
    cache::configure(config);
    queue::configure(config);
    services::configure(config, env);
    maintenance::configure(config, env);
    crate::preview::copy_preview::configure(config, env);
}
