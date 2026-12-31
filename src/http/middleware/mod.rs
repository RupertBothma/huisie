mod handle_inertia_requests;

use laravel::http::{Method, Next, middleware};
use laravel::prelude::*;

pub use handle_inertia_requests::HandleInertiaRequests;

#[middleware]
pub async fn guest_room(request: Request, next: Next) -> laravel::Result<Response> {
    let config = laravel::config();
    let settings = config.section::<crate::config::services::Huisie>();
    let Some(rooms) = &settings.playground else {
        return Ok(next.run(request).await);
    };
    if matches!(
        request.path(),
        "/auth/workos" | "/auth/workos/callback" | "/plan/session" | "/plan/session/all"
    ) || request.path().starts_with("/build/")
        || request.path().starts_with("/plan/icon-")
        || request.path() == "/plan/manifest.webmanifest"
    {
        return Ok(next.run(request).await);
    }
    let start = request.method() == Method::GET && matches!(request.path(), "/" | "/plan");
    let room = rooms.enter(request.session()?, start).await?;
    let _guard = room.gate.lock().await;
    Ok(laravel::db::using_connection(&room.name, next.run(request)).await)
}

#[middleware]
pub async fn household_routes(request: Request, next: Next) -> laravel::Result<Response> {
    let demo = crate::household::playground::enabled();
    let plan = (demo && matches!(request.path(), "/" | "/chat" | "/chat/partner"))
        || matches!(
            request.path(),
            "/plan"
                | "/auth/workos"
                | "/auth/workos/callback"
                | "/plan/household"
                | "/plan/session/all"
                | "/plan/session"
                | "/plan/actions"
                | "/plan/previews"
        );
    let shortcut = matches!(
        request.path(),
        "/plan/manifest.webmanifest" | "/plan/icon-180.png" | "/plan/icon-192.png" | "/plan/icon-512.png"
    );
    let asset = matches!(*request.method(), Method::GET | Method::HEAD)
        && (shortcut
            || request.path().strip_prefix("/build/assets/").is_some_and(|path| {
                path.split_once('.').is_some_and(|(stem, ext)| {
                    matches!(ext, "css" | "js")
                        && !stem.is_empty()
                        && stem
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                })
            }));
    if !asset && !plan && (demo || request.method() != Method::POST || request.path() != "/api/telegram") {
        laravel::abort!(404);
    }

    let mut response = next.run(request).await;
    if plan {
        if demo {
            response
                .headers_mut()
                .insert("x-robots-tag", "noindex, nofollow".parse().unwrap());
            response.headers_mut().insert(
                "permissions-policy",
                "microphone=(self), camera=(), geolocation=()".parse().unwrap(),
            );
        }
        if crate::household::home::enabled() {
            response.headers_mut().insert("content-security-policy", "default-src 'self'; base-uri 'none'; object-src 'none'; form-action 'self'; frame-ancestors 'none'; img-src 'self' data:; style-src 'self' 'unsafe-inline'".parse().unwrap());
        }
        response
            .headers_mut()
            .insert("x-frame-options", "DENY".parse().unwrap());
        response
            .headers_mut()
            .insert("x-content-type-options", "nosniff".parse().unwrap());
        response
            .headers_mut()
            .insert("cache-control", "private, no-store".parse().unwrap());
        response
            .headers_mut()
            .insert("referrer-policy", "no-referrer".parse().unwrap());
    }
    Ok(response)
}
