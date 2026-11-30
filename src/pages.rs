use crate::{models::Post, posts};
use laravel::http::Request;
use laravel::view::{View, data, view};

pub async fn static_page(request: Request) -> laravel::Result<View> {
    let name = match request.path() {
        "/about" => "blog::about",
        "/advertising" => "blog::advertising",
        "/legal" => "blog::legal",
        _ => return Err(laravel::abort(404)),
    };
    let recent_originals = if request.path() == "/about" {
        posts::articles(
            Post::query()
                .filter(Post::published.eq(true))
                .filter(Post::archived.eq(false))
                .filter(Post::original_content.eq(true))
                .order_by(Post::publish_date.desc())
                .limit(5)
                .get()
                .await?,
        )
        .await?
    } else {
        Vec::new()
    };
    Ok(view(
        name,
        data! { recent_originals, path => request.path() },
    ))
}
