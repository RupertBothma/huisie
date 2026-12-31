use super::Scope;
use crate::config::services::Huisie;
use laravel::{Result, db};

pub const PARTNERS: [i64; 2] = [1, 2];

pub fn enabled() -> bool {
    laravel::config().section::<Huisie>().home.is_some()
}

pub(super) fn agent() -> bool {
    laravel::config()
        .section::<Huisie>()
        .home
        .as_ref()
        .is_some_and(|home| home.agent)
}

pub(super) fn transferred() -> bool {
    laravel::config()
        .section::<Huisie>()
        .home
        .as_ref()
        .is_some_and(|home| home.transferred)
}

pub async fn current(scope: &Scope) -> Result<bool> {
    if scope.chat_id != 0
        || scope.access_epoch != 1
        || !PARTNERS.contains(&scope.actor_id)
        || scope.inbox_attempt.is_some()
    {
        return Ok(false);
    }
    Ok(db::query!("SELECT 1 FROM household WHERE chat_id=0 AND bot_id=0 AND partner_a=1 AND partner_b=2 AND proof_a AND proof_b AND access_epoch=1").scalar::<i64>().await?.is_some())
}
