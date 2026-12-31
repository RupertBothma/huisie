use laravel::prelude::*;

use crate::http::handlers::{chat, plans};
use laravel::http::middleware::{LimitBody, Throttle};

pub fn routes(route: &mut Router) {
    route.get("/", chat::show);
    route
        .post("/chat", chat::store)
        .middleware(LimitBody::bytes(1_350_000))
        .middleware(Throttle::per_minute(25));
    route
        .post("/chat/partner", chat::partner::update)
        .middleware(Throttle::per_minute(20));
    route.get("/plan", plans::show);
    route
        .get("/auth/workos", plans::logins::create)
        .middleware(Throttle::per_minute(15));
    route
        .get("/auth/workos/callback", plans::logins::store)
        .middleware(Throttle::per_minute(30));
    route.delete("/plan/session", plans::sessions::destroy);
    route.delete("/plan/session/all", plans::all_sessions::destroy);
    route.get("/plan/household", plans::household::show);
    route
        .put("/plan/household", plans::household::update)
        .middleware(LimitBody::bytes(2048));
    route
        .post("/plan/previews", plans::previews::store)
        .middleware(LimitBody::bytes(64 * 1024));
    route
        .post("/plan/actions", plans::actions::store)
        .middleware(LimitBody::bytes(64 * 1024));

    route.fallback(async || laravel::abort(404));
}
