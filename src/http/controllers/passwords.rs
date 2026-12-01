use laravel::auth::{Auth, RememberToken};
use laravel::db::{self, col, values};
use laravel::hash::{self, Password};
use laravel::mail::{self, Message};
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::validation::{InvalidInput, Valid, ValidRequest, Validate};
use laravel::view::View;
use serde::Deserialize;
use spatie_suspicious_login::SuspiciousLogin;

use crate::models::User;

const STATUS: &str = "If that email has an account, we've sent it a reset link.";

pub async fn request_form() -> View {
    view("blog::password-email", data! {})
}

#[derive(Deserialize, Validate)]
#[validate(anyone)]
pub struct Email {
    #[validate(required, email, max_length = 255)]
    email: String,
}

pub async fn send_link(Valid(form): Valid<Email>) -> laravel::Result<Redirect> {
    if let Some(user) = User::query()
        .filter(User::email.eq(&form.email))
        .first()
        .await?
    {
        let now = laravel::now().timestamp();
        let previous = db::table("password_reset_tokens")
            .select(["created_at"])
            .filter(col("email").eq(&user.email))
            .use_write_connection()
            .first::<(Option<Timestamp>,)>()
            .await?;
        if previous
            .and_then(|(date,)| date)
            .is_some_and(|date| now.as_second() - date.as_second() < 60)
        {
            return Ok(Redirect::to("/password/reset").with("status", STATUS));
        }
        let token = laravel::str::random(64);
        let hash = hash::make(&token).await?;
        let mut url = url::Url::parse(&format!(
            "{}/password/reset/{token}",
            laravel::config().app.url.trim_end_matches('/')
        ))?;
        url.query_pairs_mut().append_pair("email", &user.email);
        // Keep the source database token format; the native broker stores tokens in cache.
        db::transaction(async |_| {
            db::table("password_reset_tokens")
                .upsert(
                    values! {
                        email: &user.email, token: hash.as_str(), created_at: now,
                    },
                    ["email"],
                    ["token", "created_at"],
                )
                .await?;
            mail::to(&user)
                .queue(
                    Message::new()
                        .subject("Reset Password Notification")
                        .html(view(
                            "blog::mail-password-reset",
                            data! { url => url.as_str() },
                        )),
                )
                .await?;
            Ok(())
        })
        .await?;
    }
    Ok(Redirect::to("/password/reset").with("status", STATUS))
}

#[laravel::query]
pub struct ResetQuery {
    email: Option<String>,
}

pub async fn reset_form(Params(token): Params<String>, Query(query): Query<ResetQuery>) -> View {
    view(
        "blog::password-reset",
        data! { token, email => query.email.unwrap_or_default() },
    )
}

#[derive(Deserialize, Validate)]
#[validate(anyone)]
pub struct Reset {
    #[validate(required, email, max_length = 255)]
    email: String,
    #[validate(required, max_length = 255)]
    token: Password,
    #[validate(required, min_length = 8, confirmed)]
    password: Password,
}

fn invalid_token() -> laravel::Error {
    InvalidInput::new()
        .with("email", "This password reset token is invalid.")
        .into()
}

pub async fn reset(
    monitor: laravel::container::Inject<SuspiciousLogin>,
    auth: Auth<User>,
    form: ValidRequest<Reset>,
) -> laravel::Result<Redirect> {
    let (form, request) = form.into_parts();
    let cutoff = laravel::now().timestamp().as_second() - 3600;
    let entry = db::table("password_reset_tokens")
        .select(["token", "created_at"])
        .filter(col("email").eq(&form.email))
        .use_write_connection()
        .first::<(String, Option<Timestamp>)>()
        .await?;
    let (token_hash, created) = entry.ok_or_else(invalid_token)?;
    let created = created
        .filter(|date| date.as_second() >= cutoff)
        .ok_or_else(invalid_token)?;
    if !hash::check(&form.token, &token_hash).await {
        return Err(invalid_token());
    }
    let password = hash::make(&form.password).await?;
    let remember_token = RememberToken::from(laravel::str::random(60));
    let user = db::transaction(async |_| {
        // Consume exactly the verified row, so concurrent resets cannot reuse it or erase a newer link.
        let consumed = db::table("password_reset_tokens")
            .filter(
                col("email").eq(&form.email)
                    & col("token").eq(&token_hash)
                    & col("created_at").eq(created),
            )
            .delete()
            .await?;
        if consumed != 1 {
            return Err(invalid_token());
        }
        let user = User::query()
            .filter(User::email.eq(&form.email))
            .first()
            .await?
            .ok_or_else(invalid_token)?;
        User::query()
            .filter(User::id.eq(user.id))
            .update()
            .password(password)
            .remember_token(remember_token)
            .await?;
        User::query().find(user.id).await?.ok_or_else(invalid_token)
    })
    .await?;
    monitor.login(&auth, &request, &user, false).await?;
    Ok(Redirect::to(if user.admin {
        "/admin"
    } else {
        "/community"
    }))
}
