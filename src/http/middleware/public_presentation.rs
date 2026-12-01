use laravel::db::{self, col};
use laravel::http::{Middleware, Next, Request, Response};

use crate::services::content;

pub struct PublicPresentation;

impl Middleware for PublicPresentation {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if !matches!(request.path(), "/up" | "/oh-dear-health-check-results")
            && !request.path().starts_with("/feed")
        {
            laravel::view::share("path", request.path());
            if request.path() == "/" || request.path().starts_with("/newsletter") {
                laravel::view::share(
                    "page_canonical",
                    format!(
                        "{}{}",
                        laravel::config().app.url.trim_end_matches('/'),
                        request.path()
                    ),
                );
            }
            let today = laravel::time::Timestamp::now()
                .to_zoned_datetime(laravel::time::tz::TimeZone::get("Europe/Brussels")?)
                .date();
            let tomorrow = today.tomorrow()?.to_string();
            let today = today.to_string();
            let path = request.path().trim_matches('/');
            let current = || {
                db::table("ads")
                    .select(["id", "html"])
                    .filter(col("starts_at").lt(tomorrow.clone()))
                    .filter(col("ends_at").ge(today.clone()))
            };
            let specific = current()
                .filter(col("display_on_url").eq(path))
                .first::<(i64, Option<String>)>()
                .await?;
            let ad = if specific.is_some() {
                specific
            } else {
                current()
                    .filter(col("display_on_url").eq("") | col("display_on_url").is_null())
                    .first::<(i64, Option<String>)>()
                    .await?
            };
            let advertisement = ad.map(|(id, html)| {
                content::advertisement_html(html.as_deref().unwrap_or_default(), id)
            });
            laravel::view::share("advertisement", advertisement);
            let testimonial = crate::models::NewsletterTestimonial::query()
                .filter(crate::models::NewsletterTestimonial::is_active.eq(true))
                .order_by(db::random())
                .first()
                .await?;
            laravel::view::share("testimonial", testimonial);
        }
        Ok(next.run(request).await)
    }
}
