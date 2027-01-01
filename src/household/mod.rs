pub(crate) mod access;
pub(crate) mod alerts;
pub mod budget;
pub mod calendar;
pub mod decisions;
pub mod goals;
pub(crate) mod home;
pub mod intake;
mod language;
pub mod memory;
mod partners;
pub mod pi;
pub mod planning;
pub(crate) mod playground;
pub mod receipts;
pub mod reminders;
pub mod telegram;
pub mod tools;
pub mod turn;
pub mod worker;

use crate::config::services::Huisie;
use laravel::time::{Timestamp, ZonedDateTime};
use partners::PartnerNames;
pub(crate) use partners::valid_names;

pub(crate) const DEMO_CASES: &str = "docs/superpowers/plans/2026-12-29-huisie-cases.json";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Scope {
    pub chat_id: i64,
    pub actor_id: i64,
    /// Use the local inbox.id for turns and drafts. Telegram update IDs are unique only within a bot.
    pub update_id: i64,
    pub access_epoch: i64,
    /// A claimed turn must still own this attempt when a write transaction checks its scope.
    pub inbox_attempt: Option<i64>,
}

pub fn wall_now() -> i64 {
    laravel::now().timestamp().as_second()
}

pub fn domain_now() -> i64 {
    let offset = laravel::config().section::<Huisie>().demo_offset_seconds.unwrap_or(0);
    wall_now().checked_add(offset).expect("validated demo offset")
}

pub fn amsterdam_now() -> laravel::Result<ZonedDateTime> {
    Ok(Timestamp::from_second(domain_now())?.in_tz("Europe/Amsterdam")?)
}
