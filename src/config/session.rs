use laravel::config::Config;

pub fn configure(config: &mut Config) {
    // PHP sessions are intentionally not imported; keep both payloads and cookies separate.
    config.session.cookie = "freekdev_rust_session".into();
    config.session.files = "storage/framework/rust-sessions".into();
    config.session.table = "rust_sessions".into();
}
