use laravel::auth::{Auth, EmailVerification};
use laravel::container::Inject;
use laravel::hash::{self, Password};
use laravel::http::{Next, Request, Response};
use laravel::model::create;
use laravel::prelude::*;
use laravel::queue::{Queueable, job};
use laravel::time::ToSpan;
use laravel::validation::{InvalidInput, ValidRequest, Validate};
use laravel::view::View;
use serde::Deserialize;
use sha1::{Digest, Sha1};
use spatie_honeypot::{Config, Honeypot, ProtectAgainstSpam};
use spatie_mailcoach_sdk::{CreateSubscriber, Mailcoach};
use spatie_suspicious_login::SuspiciousLogin;

use crate::{models::User, newsletter::NewsletterConfig};

fn honeypot(request: &Request) -> laravel::Result<Honeypot> {
    Ok(
        Honeypot::new(request.encrypter()?.clone()).configure(Config {
            scope: "register".into(),
            ..Config::default()
        })?,
    )
}

pub async fn form(request: Request) -> laravel::Result<View> {
    Ok(view(
        "blog::register",
        data! { honeypot => honeypot(&request)?.fields()? },
    ))
}

#[laravel::http::middleware]
pub async fn protect(request: Request, next: Next) -> laravel::Result<Response> {
    ProtectAgainstSpam::new(honeypot(&request)?)
        .respond_with(spatie_honeypot::RejectSpam)
        .handle(request, next)
        .await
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
        .send()
        .await?;
        if !response.successful() {
            return Err(laravel::Error::msg(
                "Password safety check unavailable. Please try again.",
            ));
        }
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
        verification.send_link(&user).await?;
        if form.newsletter {
            SubscribeRegisteredUser { user_id: user.id }
                .dispatch()
                .await?;
        }
        Ok(user)
    })
    .await?;
    monitor.login(&auth, &request, &user, false).await?;
    Ok(Redirect::to("/community"))
}

#[derive(Queueable)]
pub struct SubscribeRegisteredUser {
    user_id: i64,
}

#[job(tries = 3, backoff = [1.minutes(), 10.minutes()])]
impl SubscribeRegisteredUser {
    async fn handle(self, client: Inject<Mailcoach>) -> laravel::Result<()> {
        crate::copy_preview::require_writable()?;
        let Some(user) = User::query().find(self.user_id).await? else {
            return Ok(());
        };
        let config = laravel::config();
        let list = &config.section::<NewsletterConfig>().email_list_uuid;
        client
            .create_subscriber(list, &CreateSubscriber::new(user.email))
            .await
            .map_err(|error| laravel::Error::new(502, error))?;
        Ok(())
    }
}
