use laravel::http::Next;
use laravel::prelude::*;

use crate::models::User;

#[laravel::http::middleware]
pub async fn authorize(request: Request, next: Next) -> laravel::Result<Response> {
    let Some(user) = request.user::<User>().await? else {
        return Ok(Redirect::to("/login").into_response());
    };
    laravel::abort_unless(user.email == "freek@spatie.be", 403)?;
    Ok(next
        .run(request)
        .await
        .with_header("cache-control", "private, no-store"))
}
