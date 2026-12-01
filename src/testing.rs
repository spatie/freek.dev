use laravel::foundation::ApplicationBuilder;

pub fn configure() -> laravel::Result<ApplicationBuilder> {
    Ok(crate::configure()?.for_testing(env!("CARGO_MANIFEST_DIR")))
}
