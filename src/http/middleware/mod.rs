mod handle_inertia_requests;

use laravel::http::{Method, Next, middleware};
use laravel::prelude::*;

pub use handle_inertia_requests::HandleInertiaRequests;

#[middleware]
pub async fn only_telegram(request: Request, next: Next) -> laravel::Result<Response> {
    if request.method() != Method::POST || request.path() != "/api/telegram" {
        laravel::abort!(404);
    }

    Ok(next.run(request).await)
}
