use laravel::routing::Router;

use crate::http::{
    handlers::mcp::{handle, unsupported},
    middleware::mcp::{authorize, origin},
};

pub fn routes(route: &mut Router) {
    route.get("/mcp/posts", unsupported).middleware(origin);
    route.delete("/mcp/posts", unsupported).middleware(origin);
    route
        .post("/mcp/posts", handle)
        .middleware(origin)
        .middleware(authorize);
}
