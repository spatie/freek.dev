use laravel::auth::{Auth, EmailVerification};
use laravel::container::Inject;
use laravel::hash::{self, Password};
use laravel::http::Request;
use laravel::model::create;
use laravel::prelude::*;
use laravel::time::ToSpan;
use laravel::validation::{InvalidInput, ValidRequest, Validate};
use laravel::view::View;
use serde::Deserialize;
use sha1::{Digest, Sha1};
use spatie_suspicious_login::SuspiciousLogin;

use crate::{
    http::middleware::registration::honeypot,
    jobs::subscribe_registered_user::SubscribeRegisteredUser, models::User,
};

pub async fn form(request: Request) -> laravel::Result<View> {
    Ok(view(
        "blog::register",
        data! { honeypot => honeypot(&request)?.fields()? },
    ))
}

#[derive(Deserialize, Validate)]
#[validate(anyone)]
pub struct Registration {
    #[validate(required, max_length = 255)]
    name: String,
    #[validate(required, email, max_length = 255, unique("users"))]
    email: String,
    #[validate(required, min_length = 8, confirmed)]
    password: Password,
    #[validate(max_length = 15, regex = r"\A[A-Za-z0-9_]+\z")]
    twitter_handle: Option<String>,
    #[serde(default)]
    newsletter: bool,
}

pub async fn register(
    auth: Auth<User>,
    monitor: Inject<SuspiciousLogin>,
    verification: EmailVerification<User>,
    form: ValidRequest<Registration>,
) -> laravel::Result<Redirect> {
    let (form, request) = form.into_parts();
    if laravel::config().app.env.is_production() {
        // HIBP receives only the first five SHA-1 characters, never the password or full hash.
        let hash = hex::encode_upper(Sha1::digest(form.password.as_str()));
        let response = laravel::http::client::get(format!(
            "https://api.pwnedpasswords.com/range/{}",
            &hash[..5]
        ))
        .header("Add-Padding", "true")
        .timeout(5.seconds())
        .ensure_successful()
        .send()
        .await
        .map_err(|error| {
            laravel::report(error);
            InvalidInput::new().with(
                "password",
                "Password safety check unavailable. Please try again.",
            )
        })?;
        if response
            .text()
            .lines()
            .filter_map(|line| line.trim().split_once(':'))
            .any(|(suffix, count)| {
                suffix.eq_ignore_ascii_case(&hash[5..])
                    && count.parse::<u64>().is_ok_and(|count| count > 0)
            })
        {
            return Err(InvalidInput::new().with("password", "This password has appeared in a data leak. Please choose a different password.").into());
        }
    }
    let password = hash::make(&form.password).await?;
    let user = laravel::db::transaction(async |_| {
        let user = create!(User {
            name: form.name,
            email: form.email,
            password,
            twitter_handle: form.twitter_handle,
            admin: false,
        })
        .await?;
        super::auth::send_verification_link(&verification, &user).await?;
        if form.newsletter {
            SubscribeRegisteredUser { user_id: user.id }
                .dispatch_sync()
                .await?;
        }
        Ok(user)
    })
    .await?;
    monitor.login(&auth, &request, &user, false).await?;
    Ok(super::auth::login_redirect(&user))
}
