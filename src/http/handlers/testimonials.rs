use std::io::Cursor;

use laravel::cache;
use laravel::http::UploadedFile;
use laravel::mail::{self, Message};
use laravel::model::create;
use laravel::prelude::*;
use laravel::time::ToSpan;
use laravel::validation::InvalidInput;
use laravel::view::View;

use crate::models::NewsletterTestimonial;

pub async fn create() -> View {
    view("blog::newsletter-recommend", data! {})
}

#[laravel::input]
#[validate(anyone)]
pub struct Submission {
    #[validate(required, max_length = 500)]
    text: String,
    #[validate(required, max_length = 255)]
    author_name: String,
    #[validate(max_length = 255)]
    author_title: Option<String>,
    #[validate(url, max_length = 255)]
    author_url: Option<String>,
    #[validate(image, max_kilobytes = 1024)]
    avatar: Option<UploadedFile>,
}

pub async fn store(request: Request) -> laravel::Result<Redirect> {
    crate::preview::copy_preview::require_writable()?;
    let form = request.validate::<Submission>().await?;
    if let Some(url) = &form.author_url {
        let url = url::Url::parse(url)?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(InvalidInput::new()
                .with("author_url", "Use an HTTP or HTTPS URL.")
                .into());
        }
    }
    let key = format!("testimonial-submission:{}", request.ip());
    // The framework's token bucket replenishes during the hour; PHP uses a fixed window.
    cache::lock(&format!("{key}:lock"), 2.minutes())?
        .block(5.seconds())
        .get(|| async {
            if cache::get::<i64>(&key).await?.unwrap_or(0) >= 15 {
                return Err(InvalidInput::new()
                    .with(
                        "text",
                        "You have submitted too many recommendations. Please try again later.",
                    )
                    .into());
            }
            let avatar = match form.avatar.as_ref() {
                Some(file) => Some(convert_avatar(file).await?),
                None => None,
            };
            let (disk, directory) = avatar_storage();
            let mut stored = None;
            let result = laravel::db::transaction(async |_| {
                let mut testimonial = create!(NewsletterTestimonial {
                    text: form.text,
                    author_name: form.author_name,
                    author_title: form.author_title,
                    author_url: form.author_url,
                    avatar_url: None::<String>,
                    is_active: false,
                    sort_order: 0,
                })
                .await?;
                if let Some(bytes) = avatar {
                    let path = format!("{directory}/{}.jpg", testimonial.id);
                    let storage = laravel::storage::disk(disk)?;
                    stored = Some(path.clone());
                    storage.put(&path, bytes).await?;
                    let url = storage.url(&path).await?;
                    NewsletterTestimonial::query()
                        .filter(NewsletterTestimonial::id.eq(testimonial.id))
                        .update()
                        .avatar_url(Some(url.clone()))
                        .await?;
                    testimonial.avatar_url = Some(url);
                }
                let approve =
                    laravel::url::temporary_signed_route(update, 1.months(), testimonial.id)?;
                let reject =
                    laravel::url::temporary_signed_route(destroy, 1.months(), testimonial.id)?;
                mail::to("freek@spatie.be")
                    .send(Message::new().subject("Testimonial submitted").html(view(
                        "blog::mail-testimonial-submitted",
                        data! { testimonial, approve, reject },
                    )))
                    .await?;
                Ok(())
            })
            .await;
            if let Err(error) = result {
                if let Some(path) = stored {
                    laravel::storage::disk(disk)?.delete(&path).await?;
                }
                return Err(error);
            }
            cache::increment_or_add(&key, 1, 1.hours()).await?;
            Ok(())
        })
        .await?;
    Ok(Redirect::to("/newsletter/recommend/thanks"))
}

async fn convert_avatar(file: &UploadedFile) -> laravel::Result<Vec<u8>> {
    let bytes = file.bytes().await?;
    tokio::task::spawn_blocking(move || {
        let invalid = || InvalidInput::new().with("avatar", "Choose a valid image up to 1 MB.");
        let mut reader = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|_| invalid())?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(64 * 1024 * 1024);
        reader.limits(limits);
        let image = reader.decode().map_err(|_| invalid())?;
        let image = image
            .resize(1024, 1024, image::imageops::FilterType::Lanczos3)
            .to_rgb8();
        let mut output = Cursor::new(Vec::new());
        image.write_to(&mut output, image::ImageFormat::Jpeg)?;
        Ok(output.into_inner())
    })
    .await?
}

fn avatar_storage() -> (&'static str, &'static str) {
    if laravel::config()
        .filesystems
        .disks
        .contains_key("object-storage")
    {
        ("object-storage", "avatars/rust-testimonials")
    } else {
        ("avatars", "rust-testimonials")
    }
}

pub async fn update(Params(id): Params<i64>) -> laravel::Result<View> {
    crate::preview::copy_preview::require_writable()?;
    NewsletterTestimonial::query()
        .find(id)
        .await?
        .or_abort(404)?;
    NewsletterTestimonial::query()
        .filter(NewsletterTestimonial::id.eq(id))
        .update()
        .is_active(true)
        .await?;
    crate::services::publication::invalidate().await?;
    Ok(view(
        "blog::notice",
        data! {
            title => "Testimonial approved",
            text => "The testimonial can now appear on the site.",
        },
    ))
}

pub async fn destroy(Params(id): Params<i64>) -> laravel::Result<View> {
    crate::preview::copy_preview::require_writable()?;
    let testimonial = NewsletterTestimonial::query()
        .find(id)
        .await?
        .or_abort(404)?;
    let (disk, directory) = avatar_storage();
    let path = format!("{directory}/{id}.jpg");
    if testimonial.avatar_url.is_some()
        && testimonial.avatar_url == Some(laravel::storage::disk(disk)?.url(&path).await?)
    {
        laravel::storage::disk(disk)?.delete(&path).await?;
    }
    NewsletterTestimonial::query()
        .filter(NewsletterTestimonial::id.eq(id))
        .delete()
        .await?;
    crate::services::publication::invalidate().await?;
    Ok(view(
        "blog::notice",
        data! {
            title => "Testimonial rejected",
            text => "The testimonial has been deleted.",
        },
    ))
}
