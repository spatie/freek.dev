use laravel::routing::Router;

use crate::http::{
    handlers::{admin, auth, community, passwords, registration, testimonials},
    middleware::{post_image_metadata::PostImageMetadata, registration::protect},
};

pub fn routes(route: &mut Router) {
    admin::routes(route);
    route.get("/newsletter/recommend", testimonials::create);
    route.post("/newsletter/recommend", testimonials::store);
    route
        .get("/testimonials/{testimonial}/approve", testimonials::update)
        .middleware(laravel::http::middleware::ValidateSignature);
    route
        .get("/testimonials/{testimonial}/reject", testimonials::destroy)
        .middleware(laravel::http::middleware::ValidateSignature);
    route
        .get("/community", community::index)
        .middleware(PostImageMetadata);
    route.get("/community/thanks", community::thanks);
    route
        .get("/community/link/create", community::form)
        .middleware(laravel::auth::Authenticate)
        .middleware(laravel::auth::RequireVerifiedEmail);
    route
        .post("/community/link/create", community::submit)
        .middleware(laravel::auth::Authenticate)
        .middleware(laravel::auth::RequireVerifiedEmail);
    route
        .get("/links/{link}/approve", community::approve)
        .middleware(laravel::http::middleware::ValidateSignature);
    route
        .get(
            "/links/{link}/approve-and-create-post",
            community::approve_and_create_post,
        )
        .middleware(laravel::http::middleware::ValidateSignature);
    route
        .get("/links/{link}/reject", community::reject)
        .middleware(laravel::http::middleware::ValidateSignature);
    route
        .middleware(laravel::auth::RedirectIfAuthenticated)
        .group(|route| {
            route.get("/register", registration::form);
            route
                .post("/register", registration::register)
                .middleware(laravel::http::middleware::Throttle::per_minute(5).bucket("register"))
                .middleware(protect);
            route.get("/login", auth::form);
            route
                .post("/login", auth::login)
                .middleware(laravel::http::middleware::Throttle::per_minute(5));
            route.get("/password/reset", passwords::request_form);
            route.get("/password/reset/{token}", passwords::reset_form);
            route
                .post("/password/email", passwords::send_link)
                .middleware(
                    laravel::http::middleware::Throttle::per_minute(6).bucket("password-email"),
                );
            route.post("/password/reset", passwords::reset).middleware(
                laravel::http::middleware::Throttle::per_minute(6).bucket("password-reset"),
            );
        });
    route.post("/logout", auth::logout);
    route
        .get("/email/verify", auth::verification_notice)
        .middleware(laravel::auth::Authenticate);
    route
        .post("/email/verify/send-link-again", auth::resend_verification)
        .middleware(laravel::auth::Authenticate)
        .middleware(
            laravel::http::middleware::Throttle::per_minute(6).bucket("verification-resend"),
        );
    route
        .get("/email/verify/{id}/{hash}", auth::verify_email)
        .middleware(laravel::auth::Authenticate)
        .middleware(laravel::http::middleware::ValidateSignature);
}
