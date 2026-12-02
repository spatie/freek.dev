use laravel::{
    container::Inject,
    http::{IntoResponse, Response, StatusCode},
    routing::Params,
};
use spatie_og_image::OgImage;

use crate::services::post_images::enabled;

pub async fn image(
    Params(filename): Params<String>,
    service: Inject<OgImage>,
) -> laravel::Result<Response> {
    if crate::preview::copy_preview::enabled() {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    if !enabled() || crate::services::post_images::reconciler_enabled() {
        let metadata = match service.metadata(&filename).await {
            Ok(metadata) => metadata,
            Err(spatie_og_image::Error::Invalid(_) | spatie_og_image::Error::NotFound) => {
                return Ok(StatusCode::NOT_FOUND.into_response());
            }
            Err(error) => return Err(error.into()),
        };
        let config = laravel::config();
        let og = config.section::<spatie_og_image::Config>();
        let path = format!("{}/{}", og.path.trim_end_matches('/'), filename);
        if laravel::storage::disk(&og.disk)?.exists(&path).await? {
            return Ok(Response::from_http(
                service.default_response(&filename).await?,
            ));
        }
        if metadata.is_none() {
            return Ok(StatusCode::NOT_FOUND.into_response());
        }
        // Keep provider-free previews useful without queueing any capture.
        return Ok(laravel::http::Redirect::to("/images/og-image.jpg")
            .into_response()
            .with_header("cache-control", "no-store"));
    }
    Ok(Response::from_http(service.response(&filename).await?))
}
