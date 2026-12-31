//! A room owns a short-lived SQLite copy of the empty demo schema. No Telegram identity is involved.
use super::{Scope, planning, wall_now};
use crate::config::services::Huisie;
use laravel::{Result, config::database::ConnectionConfig, container::Inject, db, prelude::*};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::Semaphore;

const LIFETIME: i64 = 30 * 60;
const VISITOR: &str = "playground_room";

pub(crate) struct Rooms {
    active: Mutex<HashMap<String, Arc<Room>>>,
    turns: Semaphore,
    usage: Mutex<(i64, u32)>,
}

impl Default for Rooms {
    fn default() -> Self {
        Self {
            active: Mutex::default(),
            turns: Semaphore::new(6),
            usage: Mutex::default(),
        }
    }
}

pub(crate) struct Room {
    pub name: String,
    pub until: i64,
    pub gate: tokio::sync::Mutex<()>,
    database: Inject<db::DatabaseManager>,
    _dir: tempfile::TempDir,
}

impl Drop for Room {
    fn drop(&mut self) {
        self.database.remove_connection(&self.name);
    }
}

pub(crate) fn enabled() -> bool {
    laravel::config().section::<Huisie>().playground.is_some()
}

impl Rooms {
    pub fn reserve(&self) -> Result<tokio::sync::SemaphorePermit<'_>> {
        let permit = self.turns.try_acquire().ok().or_abort(429)?;
        let mut usage = self.usage.lock().unwrap();
        let hour = wall_now() / 3600;
        if usage.0 != hour {
            *usage = (hour, 0);
        }
        if usage.1 >= 300 {
            laravel::abort!(429);
        }
        usage.1 += 1;
        Ok(permit)
    }

    pub async fn enter(self: &Arc<Self>, session: &Session, start: bool) -> Result<Arc<Room>> {
        let now = wall_now();
        if let Some(key) = session.get::<String>(VISITOR) {
            let room = self.active.lock().unwrap().get(&key).cloned();
            if let Some(room) = room.filter(|r| r.until > now) {
                return Ok(room);
            }
            session.invalidate()?;
        }
        if !start {
            laravel::abort!(401);
        }
        let dir = tempfile::Builder::new().prefix("guest-").rand_bytes(24).tempdir()?;
        let name = dir.path().file_name().unwrap().to_string_lossy().to_string();
        let path = dir.path().join("plan.sqlite").to_string_lossy().to_string();
        let database = db::manager();
        let room = Arc::new(Room {
            name: name.clone(),
            until: now + LIFETIME,
            gate: Default::default(),
            database,
            _dir: dir,
        });
        {
            let mut active = self.active.lock().unwrap();
            active.retain(|_, r| r.until > now);
            if active.len() >= 64 {
                laravel::abort!(429);
            }
            active.insert(name.clone(), room.clone());
        }
        let rooms = Arc::downgrade(self);
        let key = name.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(LIFETIME as u64)).await;
            if let Some(rooms) = rooms.upgrade() {
                rooms.active.lock().unwrap().remove(&key);
            }
        });
        // Only the empty fictional template is ever the default connection. Sessions use the memory driver.
        let setup = async {
            db::query!("VACUUM INTO {path}").statement().await?;
            room.database.add_connection(
                &name,
                ConnectionConfig::new(format!("sqlite://{path}?mode=rw")).max_connections(1),
            );
            db::using_connection(&name, planning::demo::seed_room(&name, room.until)).await
        }
        .await;
        if let Err(error) = setup {
            self.active.lock().unwrap().remove(&name);
            return Err(error);
        }
        session.put(VISITOR, name);
        Ok(room)
    }

    pub fn leave(&self, session: &Session) {
        if let Some(key) = session.pull::<String>(VISITOR) {
            self.active.lock().unwrap().remove(&key);
        }
    }
}

pub(crate) async fn expires() -> Result<i64> {
    db::query!("SELECT expires FROM guest_room")
        .scalar::<i64>()
        .await?
        .or_abort(401)
}

pub(crate) async fn partner(session: &Session) -> Result<Scope> {
    let name = session.get::<String>(VISITOR).or_abort(401)?;
    let now = wall_now();
    let actor_id = db::query!("SELECT actor FROM guest_room WHERE name={name} AND expires>{now}")
        .scalar::<i64>()
        .await?
        .or_abort(401)?;
    let scope = Scope {
        chat_id: 0,
        actor_id,
        access_epoch: 1,
        update_id: 0,
        inbox_attempt: None,
    };
    if !scope.is_current().await? {
        laravel::abort!(403);
    }
    Ok(scope)
}
