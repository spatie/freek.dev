use laravel::auth::{self, Auth, EmailVerification};
use laravel::container::Inject;
use laravel::hash::Password;
use laravel::prelude::*;
use laravel::validation::{ValidRequest, Validate, ValidatesRequest};
use laravel::view::View;
use serde::Deserialize;
use spatie_suspicious_login::SuspiciousLogin;

use crate::models::User;

#[derive(Deserialize, Validate)]
pub struct Login {
    #[validate(required, email)]
    email: String,
    #[validate(required)]
    password: Password,
    #[serde(default)]
    remember: bool,
}

impl ValidatesRequest for Login {
    async fn authorize(_: &Request) -> laravel::Result<bool> {
        Ok(true)
    }
}

#[auth::page(login)]
pub async fn form() -> View {
    view("blog::login", data! {})
}

pub async fn login(
    monitor: Inject<SuspiciousLogin>,
    auth: Auth<User>,
    form: ValidRequest<Login>,
) -> laravel::Result<Redirect> {
    let (form, request) = form.into_parts();
    let user = monitor
        .attempt(&auth, &request, &form.email, &form.password, form.remember)
        .await?;
    Ok(Redirect::to(if user.admin {
        "/admin"
    } else {
        "/community"
    }))
}

pub async fn logout(auth: Auth<User>) -> laravel::Result<Redirect> {
    auth.logout().await?;
    Ok(Redirect::to("/"))
}

#[auth::page(verification_notice)]
pub async fn verification_notice() -> View {
    view("blog::verify-email", data! {})
}

pub async fn resend_verification(
    user: laravel::auth::Authenticated<User>,
    verification: EmailVerification<User>,
) -> laravel::Result<Redirect> {
    verification.send_link(&user).await?;
    Ok(Redirect::to("/email/verify").with("status", "Verification email sent!"))
}

#[auth::page(verify_email)]
pub async fn verify_email(verification: EmailVerification<User>) -> laravel::Result<View> {
    verification.verify().await?;
    Ok(view(
        "blog::notice",
        data! { title => "Email verified", text => "Your email address has been verified." },
    ))
}
