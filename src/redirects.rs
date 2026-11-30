use laravel::db;
use laravel::http::{Middleware, Next, Request, Response};
use spatie_missing_page_redirector::{
    RedirectRequest, RedirectRule, RedirectRules, Redirector, RedirectsMissingPages,
};

use crate::models::Post;

pub struct LegacyRedirects;

impl Middleware for LegacyRedirects {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        RedirectsMissingPages::new(LegacyUrls, &laravel::config().app.url)?
            .handle(request, next)
            .await
    }
}

struct LegacyUrls;

impl Redirector for LegacyUrls {
    async fn redirects(&self, request: &RedirectRequest) -> laravel::Result<RedirectRules> {
        let slug = request.path().trim_start_matches('/');
        if !slug.contains('/')
            && let Some(post) = Post::query().filter(Post::slug.eq(slug)).first().await?
        {
            return Ok(RedirectRules::new([RedirectRule::new(
                request.path(),
                &post.path(),
            )?]));
        }
        let rows = db::table("redirects")
            .select(["old_url", "new_url"])
            .get::<(String, String)>()
            .await?;
        let rules = rows
            .into_iter()
            .map(|(old, new)| RedirectRule::new(&old, &new))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(RedirectRules::new(rules))
    }
}
