use laravel::auth::{Authenticatable, MustVerifyEmail, RememberToken};
use laravel::hash::PasswordHash;
use laravel::model::model;
use laravel::time::Timestamp;

#[model]
#[derive(Authenticatable, MustVerifyEmail)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub email: String,
    pub email_verified_at: Option<Timestamp>,
    pub admin: bool,
    pub twitter_handle: Option<String>,
    #[serde(skip)]
    pub password: PasswordHash,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
}

impl spatie_suspicious_login::LoginUser for User {
    fn suspicious_login_email(&self) -> Option<&str> {
        Some(&self.email)
    }
}

impl From<&User> for laravel::mail::Address {
    fn from(user: &User) -> Self {
        Self::new(&user.email)
    }
}
