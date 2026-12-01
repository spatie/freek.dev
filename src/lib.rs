mod bootstrap;
mod config;
mod routes;

pub use bootstrap::application;

// Stable logical module names preserve queued job identities and the public application API.
#[path = "http/controllers/admin/mod.rs"]
mod admin;
#[path = "http/controllers/auth.rs"]
mod auth;
#[path = "services/community.rs"]
pub mod community;
#[path = "services/content.rs"]
mod content;
#[cfg(feature = "fixtures")]
#[path = "preview/copy_index.rs"]
mod copy_index;
#[path = "preview/copy_preview.rs"]
pub mod copy_preview;
#[path = "jobs/edge_cache.rs"]
pub mod edge_cache;
#[path = "http/controllers/feeds.rs"]
mod feeds;
#[cfg(feature = "fixtures")]
#[path = "preview/fixture_index.rs"]
mod fixture_index;
#[cfg(feature = "fixtures")]
#[path = "preview/fixture_reopen.rs"]
mod fixture_reopen;
#[cfg(feature = "fixtures")]
#[path = "preview/fixtures.rs"]
pub mod fixtures;
#[path = "http/controllers/health_endpoint.rs"]
mod health_endpoint;
#[path = "http/controllers/mcp.rs"]
mod mcp;
#[path = "services/mcp.rs"]
mod mcp_tools;
pub mod models;
#[path = "services/newsletter.rs"]
mod newsletter;
#[path = "services/newsletter_draft.rs"]
mod newsletter_draft;
#[path = "services/pages.rs"]
mod pages;
#[path = "http/controllers/passwords.rs"]
mod passwords;
#[path = "services/popular.rs"]
pub mod popular;
#[path = "services/post_images.rs"]
pub mod post_images;
#[path = "services/posts.rs"]
mod posts;
#[path = "services/publication.rs"]
pub mod publication;
#[path = "http/middleware/redirects.rs"]
mod redirects;
#[path = "services/registration.rs"]
mod registration;
#[path = "http/middleware/response_cache.rs"]
mod response_cache;
#[path = "console/schedule.rs"]
mod schedules;
#[path = "services/search.rs"]
mod search;
#[path = "jobs/social.rs"]
pub mod social;
#[path = "jobs/tagging.rs"]
pub mod tagging;
#[path = "http/controllers/topics.rs"]
mod topics;
