use laravel::http::{Middleware, Next, Request, Response};

#[derive(Clone, Copy)]
pub struct PostImageMetadata;

impl Middleware for PostImageMetadata {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if crate::preview::copy_preview::enabled() {
            return Ok(next.run(request).await);
        }
        spatie_og_image::RenderOgImage.handle(request, next).await
    }
}
