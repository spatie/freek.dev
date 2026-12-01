use laravel::http::{Next, Request, Response};
use spatie_honeypot::{Config, Honeypot, ProtectAgainstSpam};

pub(crate) fn honeypot(request: &Request) -> laravel::Result<Honeypot> {
    Ok(
        Honeypot::new(request.encrypter()?.clone()).configure(Config {
            scope: "register".into(),
            ..Config::default()
        })?,
    )
}

#[laravel::http::middleware]
pub async fn protect(request: Request, next: Next) -> laravel::Result<Response> {
    ProtectAgainstSpam::new(honeypot(&request)?)
        .respond_with(spatie_honeypot::RejectSpam)
        .handle(request, next)
        .await
}
