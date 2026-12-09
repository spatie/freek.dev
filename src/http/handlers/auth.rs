use laravel::auth::{self, Auth, EmailVerification, MustVerifyEmail, VerificationEmail};
use laravel::container::Inject;
use laravel::cookie::Cookie;
use laravel::hash::Password;
use laravel::mail;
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
    Ok(login_redirect(&user))
}

pub(super) fn login_redirect(user: &User) -> Redirect {
    let mut redirect = Redirect::to(if user.admin { "/admin" } else { "/community" });
    if user.admin {
        redirect = redirect.with_cookie(Cookie::new("admin", "1").forever().http_only(false));
    }
    redirect
}

pub async fn logout(auth: Auth<User>) -> laravel::Result<Redirect> {
    auth.logout().await?;
    Ok(Redirect::to("/").without_cookie("admin"))
}

#[auth::page(verification_notice)]
pub async fn verification_notice() -> View {
    view("blog::verify-email", data! {})
}

pub async fn resend_verification(
    user: laravel::auth::Authenticated<User>,
    verification: EmailVerification<User>,
) -> laravel::Result<Redirect> {
    send_verification_link(&verification, &user).await?;
    Ok(Redirect::to("/email/verify").with("status", "Verification email sent!"))
}

pub(super) async fn send_verification_link(
    verification: &EmailVerification<User>,
    user: &User,
) -> laravel::Result<()> {
    if user.has_verified_email() {
        return Ok(());
    }
    mail::to(user)
        .send(VerificationEmail {
            url: verification.url(user)?,
        })
        .await?;
    Ok(())
}

#[auth::page(verify_email)]
pub async fn verify_email(verification: EmailVerification<User>) -> laravel::Result<View> {
    verification.verify().await?;
    Ok(view(
        "blog::notice",
        data! { title => "Email verified", text => "Your email address has been verified." },
    ))
}
