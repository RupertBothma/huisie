use crate::household::telegram;
use laravel::http::middleware::LimitBody;
use laravel::prelude::*;

pub fn routes(route: &mut Router) {
    route
        .post("/telegram", telegram::receive)
        .middleware(LimitBody::bytes(256 * 1024))
        .middleware(telegram::authenticate);
}
