mod handle_inertia_requests;

use laravel::http::{Method, Next, middleware};
use laravel::prelude::*;

pub use handle_inertia_requests::HandleInertiaRequests;

#[middleware]
pub async fn household_routes(request: Request, next: Next) -> laravel::Result<Response> {
    let plan = matches!(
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
    if !asset && !plan && (request.method() != Method::POST || request.path() != "/api/telegram") {
        laravel::abort!(404);
    }

    let mut response = next.run(request).await;
    if plan {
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
