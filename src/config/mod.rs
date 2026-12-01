mod cache;
mod queue;
pub mod services;
mod session;

use laravel::config::{Config, Env};

pub fn configure(config: &mut Config, env: &Env) {
    session::configure(config);
    cache::configure(config);
    queue::configure(config);
    services::configure(config, env);
    crate::preview::copy_preview::configure(config, env);
}
