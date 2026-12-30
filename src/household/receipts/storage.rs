use super::{DraftRef, Scope, telegram, unavailable, wall_now};
use crate::config::services::Huisie;
use laravel::{Result, db};
use sha2::{Digest, Sha256};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use tokio::{fs, io::AsyncWriteExt};

pub(crate) fn directory() -> Result<PathBuf> {
    let config = laravel::config();
    let dir = config.section::<Huisie>().photo_dir.as_ref().ok_or_else(unavailable)?;
    let meta = dir.symlink_metadata().map_err(|_| unavailable())?;
    if !dir.is_absolute()
        || !meta.is_dir()
        || meta.permissions().mode() & 0o777 != 0o700
        || dir.canonicalize()?.starts_with(config.app.base_path.canonicalize()?)
    {
        return Err(unavailable());
    }
    Ok(dir.to_owned())
}

fn path(name: &str) -> Result<PathBuf> {
    if name.len() != 40 || !name.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(unavailable());
    }
    Ok(directory()?.join(name))
}

fn digest(chat_id: i64, image: &[u8]) -> Vec<u8> {
    Sha256::new()
        .chain_update(chat_id.to_be_bytes())
        .chain_update(image)
        .finalize()
        .to_vec()
}

pub(super) enum Claim {
    New { id: i64, filename: String },
    Pending { id: i64 },
    Existing { target: DraftRef, expense: i64 },
}

pub(super) async fn claim(scope: &Scope, image: &[u8]) -> Result<Claim> {
    if !telegram::jpeg(image) {
        return Err(unavailable());
    }
    let filename = laravel::str::random(40);
    path(&filename)?;
    let digest = digest(scope.chat_id, image);
    let deadline = wall_now() + 60;
    db::transaction(async |tx| {
        if !scope.is_current().await? {
            return Err(unavailable());
        }
        let id = db::query!(
            tx,
            "INSERT INTO receipts(chat_id,digest,filename,inbox_id,attempt,claim_until)
            VALUES({scope.chat_id},{digest},{filename},{scope.update_id},{scope.inbox_attempt},{deadline})
            ON CONFLICT(chat_id,digest) DO NOTHING RETURNING id"
        )
        .insert_returning_id()
        .await?;
        if let Some(id) = id {
            return Ok(Claim::New { id, filename });
        }
        let row = db::query!(
            tx,
            "SELECT id,draft_id,version,expense_id FROM receipts
             WHERE chat_id={scope.chat_id} AND digest={digest}"
        )
        .select_one()
        .await?
        .ok_or_else(unavailable)?;
        let Some(expense) = row.try_get::<Option<i64>>("expense_id")? else {
            return Ok(Claim::Pending { id: row.try_get("id")? });
        };
        Ok(Claim::Existing {
            target: DraftRef {
                id: row.try_get("draft_id")?,
                version: row.try_get("version")?,
            },
            expense,
        })
    })
    .await
}

pub(super) async fn write(name: &str, image: &[u8]) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path(name)?)
        .await?;
    file.write_all(image).await?;
    file.sync_all().await?;
    Ok(())
}

pub(super) async fn read(chat_id: i64, name: &str, hash: &[u8]) -> Result<Vec<u8>> {
    let path = path(name)?;
    let meta = fs::symlink_metadata(&path).await?;
    if !meta.is_file() || meta.permissions().mode() & 0o777 != 0o600 || meta.len() > telegram::MAX_MEDIA as u64 {
        return Err(unavailable());
    }
    let bytes = fs::read(path).await?;
    if !telegram::jpeg(&bytes) || digest(chat_id, &bytes) != hash {
        return Err(unavailable());
    }
    Ok(bytes)
}

// Leave the opaque filename in SQLite until unlink succeeds, including across worker crashes.
pub(super) async fn reap(chat: i64) -> Result<()> {
    let now = wall_now();
    let rows = db::query!(
        "SELECT r.id,r.filename,r.draft_id,r.expense_id FROM receipts r
        LEFT JOIN drafts d ON d.chat_id=r.chat_id AND d.id=r.draft_id
        JOIN inbox i ON i.chat_id=r.chat_id AND i.id=r.inbox_id
        WHERE r.chat_id={chat} AND r.filename IS NOT NULL AND (
           r.removed=1 OR (r.expense_id IS NULL AND (
            (d.id IS NOT NULL AND (d.status!='pending' OR d.expires_at<={now}
                OR d.access_epoch!=(SELECT access_epoch FROM household WHERE chat_id=r.chat_id)))
            OR (d.id IS NULL AND CASE WHEN r.attempt IS NULL THEN r.claim_until<={now}
                ELSE i.state!='leased' OR i.attempts!=r.attempt OR i.lease_until<={now} OR i.expires_at<={now} END)
           )))"
    )
    .select()
    .await?;
    for row in rows {
        let id: i64 = row.try_get("id")?;
        let name: String = row.try_get("filename")?;
        let staged = row.try_get::<Option<i64>>("expense_id")?.is_none();
        if staged {
            let draft: Option<i64> = row.try_get("draft_id")?;
            let retired = db::transaction(async |tx| {
                let retired = db::query!(
                    tx,
                    "UPDATE receipts SET removed=1 WHERE chat_id={chat} AND id={id}
                     AND draft_id IS {draft} AND expense_id IS NULL"
                )
                .update()
                .await?;
                if retired == 1 {
                    db::query!(
                        tx,
                        "UPDATE drafts SET status='superseded',payload=NULL
                         WHERE chat_id={chat} AND id={draft} AND status='pending'"
                    )
                    .update()
                    .await?;
                }
                Ok(retired == 1)
            })
            .await?;
            if !retired {
                continue;
            }
        }
        let Ok(file) = path(&name) else {
            continue;
        };
        if let Err(error) = fs::remove_file(file).await
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!("Receipt cleanup deferred");
            continue;
        }
        if !staged {
            db::query!("UPDATE receipts SET filename=NULL WHERE chat_id={chat} AND id={id} AND removed=1")
                .update()
                .await?;
        } else {
            db::query!("DELETE FROM receipts WHERE chat_id={chat} AND id={id} AND expense_id IS NULL")
                .delete()
                .await?;
        }
    }
    Ok(())
}
