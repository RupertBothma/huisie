mod storage;

use super::{
    Scope,
    budget::{self, Purchase, merchant},
    intake::{self, Field, Intent, euros, valid_date},
    telegram::{self, Media},
    turn::{self, Action, Button, DraftRef, Part, Purpose, ReplySpec},
    wall_now,
    worker::queue,
};
use laravel::{Result, db};
use serde::{Deserialize, Serialize};
use storage::Claim;
pub(crate) use storage::directory as photo_directory;

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Review { target: DraftRef },
    Edit { target: DraftRef },
    Found { target: DraftRef, ids: Vec<i64> },
    Photo { target: DraftRef, id: i64 },
    Removal { target: DraftRef, id: i64 },
    Pending { id: i64 },
    Filed,
    Attached,
    Retake,
    Removed { id: i64 },
    Kept,
    Unavailable,
    NoStorage,
}

fn unavailable() -> laravel::Error {
    laravel::Error::msg("Receipt unavailable")
}

fn reply(part: Reply) -> Result<ReplySpec> {
    ReplySpec::new(vec![Part::Receipt(part)])
}

pub(super) async fn reap(chat: i64) -> Result<()> {
    storage::reap(chat).await
}

pub(super) async fn photo(scope: &Scope, file_id: &str) -> Result<ReplySpec> {
    if storage::directory().is_err() {
        return reply(Reply::NoStorage);
    }
    let Ok(bytes) = telegram::download(file_id, Media::Photo).await else {
        return reply(Reply::Unavailable);
    };
    review_receipt(scope, &bytes).await
}

pub async fn review_receipt(scope: &Scope, image: &[u8]) -> Result<ReplySpec> {
    if !scope.is_current().await? || telegram::verify_group().await? != Some(scope.access_epoch) {
        return Err(unavailable());
    }
    let claim = storage::claim(scope, image).await?;
    let (id, filename) = match claim {
        Claim::New { id, filename } => (id, filename),
        Claim::Pending { id } => return reply(Reply::Pending { id }),
        Claim::Existing { target, expense } => {
            return db::transaction(async |_| {
                if !scope.is_current().await? {
                    return Err(unavailable());
                }
                let period: String =
                    db::query!("SELECT period FROM expenses WHERE chat_id={scope.chat_id} AND id={expense}")
                        .scalar()
                        .await?
                        .ok_or_else(unavailable)?;
                let (_, mut replies) = budget::result(scope, target, &period, expense).await?;
                replies[0].parts.insert(0, Part::Receipt(Reply::Filed));
                intake::prepared(scope, &replies).await?;
                Ok(replies.remove(0))
            })
            .await;
        }
    };
    let result = async {
        let Ok(intent) = intake::extract_receipt(image).await else {
            return Ok(None);
        };
        db::transaction(async |tx| {
            if !scope.is_current().await? {
                return Err(unavailable());
            }
            let target = turn::draft(scope, 0, Purpose::Intake, &intent)
                .await?
                .ok_or_else(unavailable)?;
            let changed = db::query!(
                tx,
                "UPDATE receipts SET draft_id={target.id} WHERE chat_id={scope.chat_id} AND id={id}
                 AND draft_id IS NULL AND filename={filename} AND removed=0
                 AND inbox_id={scope.update_id} AND attempt IS {scope.inbox_attempt}"
            )
            .update()
            .await?;
            if changed != 1 {
                return Err(unavailable());
            }
            storage::write(&filename, image).await?;
            let preview = reply(Reply::Review { target })?;
            intake::prepared(scope, std::slice::from_ref(&preview)).await?;
            Ok(Some(preview))
        })
        .await
    }
    .await;
    if !matches!(result, Ok(Some(_))) {
        db::query!("UPDATE receipts SET removed=1 WHERE chat_id={scope.chat_id} AND id={id} AND draft_id IS NULL")
            .update()
            .await?;
        reap(scope.chat_id).await?;
    }
    match result? {
        Some(review) => Ok(review),
        None => reply(Reply::Unavailable),
    }
}

pub async fn file_receipt(scope: &Scope, draft_id: i64, existing_expense: Option<i64>) -> Result<i64> {
    let action = existing_expense
        .map(Action::AttachReceipt)
        .unwrap_or(Action::SaveReceipt {
            separate: false,
            reservation: None,
        });
    let target = budget::bound(scope, action, draft_id).await?;
    confirm(scope, target, action).await?.ok_or_else(unavailable)
}

fn purchase(intent: &Intent) -> Option<(Purchase, &str)> {
    let Intent::Receipt {
        total: Some(total),
        date: Some(date),
        currency: Some(currency),
        category: Some(category),
        checks,
        shop,
        items,
    } = intent
    else {
        return None;
    };
    if *total <= 0
        || !valid_date(date)
        || currency != "EUR"
        || !matches!(category.as_str(), "groceries" | "personal")
        || !checks.uncertain.is_empty()
        || items.join(", ").encode_utf16().count() > 2500
    {
        return None;
    }
    Some((
        Purchase {
            amount: *total,
            date: date.clone(),
            shop: Some(merchant(shop.clone())?),
        },
        category,
    ))
}

#[derive(db::FromRow)]
struct Match {
    id: i64,
    shop: Option<String>,
    can_attach: i64,
}

fn shop_key(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

async fn similar(scope: &Scope, purchase: &Purchase, category: &str) -> Result<Vec<Match>> {
    let shop = shop_key(purchase.shop.as_deref().ok_or_else(unavailable)?);
    let mut candidates = db::query!(
        "SELECT e.id,coalesce(r.shop,e.shop) AS shop,r.id IS NULL AS can_attach
         FROM confirmed_expenses e LEFT JOIN receipts r
            ON r.chat_id=e.chat_id AND r.expense_id=e.id AND r.removed=0
         WHERE e.chat_id={scope.chat_id} AND e.on_date={purchase.date}
            AND e.amount={purchase.amount} AND e.category={category} ORDER BY e.id DESC"
    )
    .select_as::<Match>()
    .await?;
    // Personal purchases are labelled by item, not by merchant. Ask which matching entry to attach.
    if category == "groceries" {
        candidates.retain(|candidate| candidate.shop.as_deref().is_none_or(|name| shop_key(name) == shop));
    }
    Ok(candidates)
}

async fn confirm(scope: &Scope, target: DraftRef, action: Action) -> Result<Option<i64>> {
    db::transaction(async |_| {
        if !scope.is_current().await? {
            return Ok(None);
        }
        let now = wall_now();
        let pending = db::query!(
            "SELECT d.payload,r.filename,r.digest FROM drafts d
             JOIN receipts r ON r.chat_id=d.chat_id AND r.draft_id=d.id
             WHERE d.chat_id={scope.chat_id} AND d.id={target.id} AND d.version={target.version}
               AND d.access_epoch={scope.access_epoch} AND d.purpose='intake' AND d.expires_at>{now}
               AND d.status='pending' AND r.expense_id IS NULL AND r.removed=0"
        )
        .select_one()
        .await?;
        let validated = if let Some(row) = pending {
            // Even refreshing a stale match replaces a draft and enqueues another review.
            if turn::leased_callback(scope, None).await? != Some((target, action)) {
                return Ok(None);
            }
            let intent: Intent = serde_json::from_str(&row.try_get::<String>("payload")?)?;
            let (purchase, category) = purchase(&intent).ok_or_else(unavailable)?;
            let personal = category == "personal";
            let matches = similar(scope, &purchase, category).await?;
            let current = match action {
                Action::AttachReceipt(id) => matches.iter().any(|e| e.id == id && e.can_attach == 1),
                Action::SaveReceipt { separate, reservation } => {
                    let eligible = if let Some(id) = reservation {
                        budget::reservations(scope, &purchase.date[..7])
                            .await?
                            .iter()
                            .any(|h| h.id == id)
                    } else {
                        true
                    };
                    !personal && eligible && (separate || matches.is_empty())
                }
                _ => return Err(unavailable()),
            };
            if !current {
                replace_review(scope, target, &intent, true).await?;
                return Ok(None);
            }
            storage::read(
                scope.chat_id,
                &row.try_get::<String>("filename")?,
                &row.try_get::<Vec<u8>>("digest")?,
            )
            .await?;
            let Intent::Receipt { items, shop, .. } = intent else {
                return Err(unavailable());
            };
            Some((purchase, shop, serde_json::to_string(&items)?, personal))
        } else {
            None
        };
        turn::consume(scope, target, action, async || {
            let (purchase, shop, items, personal) = validated.ok_or_else(unavailable)?;
            let (id, replies) = if let Action::AttachReceipt(id) = action {
                if personal {
                    (id, vec![reply(Reply::Attached)?])
                } else {
                    let (_, mut replies) = budget::result(scope, target, &purchase.date[..7], id).await?;
                    replies[0].parts.insert(0, Part::Receipt(Reply::Attached));
                    (id, replies)
                }
            } else {
                budget::save(scope, target, action, purchase).await?
            };
            let action = serde_json::to_string(&action)?;
            let changed = db::query!(
                "UPDATE receipts SET expense_id={id},shop={shop},items={items},version={target.version},action={action}
                 WHERE chat_id={scope.chat_id} AND draft_id={target.id} AND expense_id IS NULL AND removed=0"
            )
            .update()
            .await?;
            if changed != 1 {
                return Err(unavailable());
            }
            Ok((id, replies))
        })
        .await
    })
    .await
}

pub(super) async fn callback(scope: &Scope, target: DraftRef, action: Action) -> Result<()> {
    let now = wall_now();
    let Some(purpose) = db::query!(
        "SELECT purpose FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
        AND access_epoch={scope.access_epoch} AND status='pending' AND expires_at>{now}"
    )
    .scalar::<String>()
    .await?
    else {
        return Ok(());
    };
    let answer = match action {
        Action::SaveReceipt { .. } | Action::AttachReceipt(_) => {
            confirm(scope, target, action).await?;
            return Ok(());
        }
        Action::EditReceipt if purpose == "intake" => {
            revise(scope, target, None).await?;
            return Ok(());
        }
        Action::RetakeReceipt | Action::KeepPhoto | Action::RemovePhoto(_) => {
            turn::consume(scope, target, action, async || {
                let (id, result) = match action {
                    Action::RetakeReceipt => (target.id, Reply::Retake),
                    Action::RemovePhoto(id) => {
                        let changed = db::query!(
                            "UPDATE receipts SET removed=1 WHERE chat_id={scope.chat_id} AND id={id}
                             AND removed=0 AND expense_id IS NOT NULL AND id=(
                               SELECT payload FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id})"
                        )
                        .update()
                        .await?;
                        if changed != 1 {
                            return Err(unavailable());
                        }
                        (id, Reply::Removed { id })
                    }
                    _ => (target.id, Reply::Kept),
                };
                Ok((id, vec![reply(result)?]))
            })
            .await?;
            return Ok(());
        }
        Action::EarlierReceipts if purpose == "receipt_menu" => {
            let Some(payload) = continuation(scope, target).await? else {
                return Ok(());
            };
            page(scope, 0, serde_json::from_str(&payload)?).await?
        }
        Action::OpenReceipt(id) if matches!(purpose.as_str(), "receipt_menu" | "budget_menu") => {
            let target = turn::draft(scope, 0, Purpose::ReceiptMenu, &id)
                .await?
                .ok_or_else(unavailable)?;
            Reply::Photo { target, id }
        }
        Action::PreviewRemoval(id) if matches!(purpose.as_str(), "receipt_menu" | "budget_menu") => {
            let target = turn::draft(scope, 0, Purpose::RemovePhoto, &id)
                .await?
                .ok_or_else(unavailable)?;
            Reply::Removal { target, id }
        }
        _ => return Ok(()),
    };
    queue(scope, &format!("receipt:{}", scope.update_id), &[reply(answer)?]).await
}

pub(super) async fn edit(scope: &Scope, target: DraftRef, text: &str) -> Result<()> {
    db::transaction(async |_| {
        if scope.is_current().await? {
            revise(scope, target, Some(text.trim())).await?;
        }
        Ok(())
    })
    .await
}

async fn revise(scope: &Scope, target: DraftRef, text: Option<&str>) -> Result<()> {
    let now = wall_now();
    let editing = i64::from(text.is_some());
    let Some(payload) = db::query!(
        "SELECT d.payload FROM drafts d JOIN receipts r ON r.chat_id=d.chat_id AND r.draft_id=d.id
        WHERE d.chat_id={scope.chat_id} AND d.id={target.id} AND d.version={target.version} AND d.status='pending'
        AND d.access_epoch={scope.access_epoch} AND d.expires_at>{now} AND r.expense_id IS NULL AND r.removed=0
        AND (({editing}=1 AND d.purpose='edit_receipt' AND d.actor_id={scope.actor_id})
            OR ({editing}=0 AND d.purpose='intake'))"
    )
    .scalar::<String>()
    .await?
    else {
        return Ok(());
    };
    let mut intent: Intent = serde_json::from_str(&payload)?;
    let reviewed = text.is_some_and(|text| correct(&mut intent, text));
    replace_review(scope, target, &intent, reviewed).await
}

async fn replace_review(scope: &Scope, target: DraftRef, intent: &Intent, reviewed: bool) -> Result<()> {
    let purpose = if reviewed {
        Purpose::Intake
    } else {
        Purpose::EditReceipt
    }
    .name();
    let payload = serde_json::to_string(&intent)?;
    db::query!(
        "UPDATE drafts SET actor_id={scope.actor_id},version=version+1,payload={payload},purpose={purpose},
            reply_message_id=NULL
        WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}"
    )
    .update()
    .await?;
    let target = DraftRef {
        id: target.id,
        version: target.version + 1,
    };
    let result = if reviewed {
        Reply::Review { target }
    } else {
        Reply::Edit { target }
    };
    queue(
        scope,
        &format!("edit-receipt:{}:{}", target.id, target.version),
        &[reply(result)?],
    )
    .await
}

// Item labels can include units and price punctuation. Keep each label on one line.
pub(super) fn item_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.encode_utf16().count() <= 120
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

fn correct(intent: &mut Intent, text: &str) -> bool {
    let Intent::Receipt {
        shop, items, checks, ..
    } = intent
    else {
        return false;
    };
    let (name, value) = text.split_once([' ', ':']).unwrap_or(("", text));
    let value = value.trim();
    let field = match name.to_lowercase().as_str() {
        "shop" => {
            let Some(name) = merchant(Some(value.into())) else {
                return false;
            };
            *shop = Some(name);
            return true;
        }
        "items" => {
            let names = value.split(',').map(str::trim);
            if !names.clone().all(item_name) {
                return false;
            }
            *items = names.map(str::to_owned).collect();
            return true;
        }
        "amount" | "total" => Field::Amount,
        "date" => Field::Date,
        "category" => Field::Category,
        "currency" => Field::Currency,
        "" => checks.uncertain.first().copied().unwrap_or(Field::Amount),
        _ => return false,
    };
    intent.correct(field, value)
}

pub(super) async fn command(scope: &Scope, text: &str) -> Result<Vec<ReplySpec>> {
    db::transaction(async |_| {
        if !scope.is_current().await? {
            return Ok(vec![]);
        }
        let terms = text.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        let result = lookup(scope, 0, &terms, None, None).await?;
        intake::prepared(scope, std::slice::from_ref(&result)).await?;
        Ok(vec![result])
    })
    .await
}

pub(super) async fn lookup(
    scope: &Scope,
    index: i64,
    terms: &[String],
    period: Option<&str>,
    category: Option<&str>,
) -> Result<ReplySpec> {
    let search = Search {
        terms: terms.to_vec(),
        period: period.map(str::to_owned),
        category: category.map(str::to_owned),
        before: None,
    };
    reply(page(scope, index, search).await?)
}

#[derive(Deserialize, Serialize)]
struct Search {
    terms: Vec<String>,
    period: Option<String>,
    category: Option<String>,
    before: Option<i64>,
}

// Keep search terms only in a short-lived draft. The outbox holds receipt references.
async fn continuation(scope: &Scope, target: DraftRef) -> Result<Option<String>> {
    db::query!(
        "SELECT payload FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
            AND access_epoch={scope.access_epoch} AND purpose='receipt_menu' AND json_type(payload)='object'"
    )
    .scalar()
    .await
}

const PAGE_SIZE: usize = 10;

async fn page(scope: &Scope, index: i64, mut search: Search) -> Result<Reply> {
    let count = PAGE_SIZE as i64 + 1;
    let terms = serde_json::to_string(&search.terms)?;
    let period = search.period.as_deref();
    let category = search.category.as_deref();
    let before = search.before;
    let rows = db::query!(
        "SELECT r.id FROM receipts r JOIN expenses e ON e.chat_id=r.chat_id AND e.id=r.expense_id
        LEFT JOIN reversals v ON v.chat_id=e.chat_id AND v.expense_id=e.id
        WHERE r.chat_id={scope.chat_id} AND (v.expense_id IS NULL OR r.removed=0)
          AND ({period} IS NULL OR e.period={period}) AND ({category} IS NULL OR e.category={category})
          AND ({before} IS NULL OR (e.on_date,e.id,r.id)<(
            SELECT p.on_date,p.id,c.id FROM receipts c JOIN expenses p ON p.chat_id=c.chat_id AND p.id=c.expense_id
            WHERE c.chat_id={scope.chat_id} AND c.id={before}))
        AND NOT EXISTS (SELECT 1 FROM json_each({terms}) t WHERE trim(t.value)='' OR (
            instr(lower(r.shop),lower(trim(t.value)))=0 AND e.category!=lower(trim(t.value)) AND e.period!=trim(t.value)
            AND NOT EXISTS (SELECT 1 FROM json_each(r.items) i WHERE instr(lower(i.value),lower(trim(t.value)))>0)))
        ORDER BY e.on_date DESC,e.id DESC,r.id DESC LIMIT {count}"
    )
    .select()
    .await?;
    let ids = rows
        .iter()
        .take(PAGE_SIZE)
        .map(|row| row.try_get("id"))
        .collect::<Result<Vec<i64>>>()?;
    let next = (rows.len() > PAGE_SIZE).then(|| {
        search.before = ids.last().copied();
        search
    });
    let target = turn::draft(scope, index, Purpose::ReceiptMenu, &next)
        .await?
        .ok_or_else(unavailable)?;
    Ok(Reply::Found { target, ids })
}

#[derive(db::FromRow)]
struct Record {
    expense_id: i64,
    category: String,
    shop: String,
    on_date: String,
    amount: i64,
    removed: i64,
    undone: i64,
    filename: Option<String>,
    digest: Vec<u8>,
}

impl Record {
    fn describe(&self) -> String {
        format!(
            "{}{} · {} · {} · {} · purchase #{}",
            if self.undone == 1 { "Undone · " } else { "" },
            self.shop,
            self.on_date,
            euros(self.amount),
            self.category,
            self.expense_id
        )
    }
}

async fn record(scope: &Scope, id: i64) -> Result<Option<Record>> {
    db::query!(
        "SELECT r.expense_id,r.shop,e.category,e.on_date,e.amount,r.removed,r.filename,r.digest,
            reversal.expense_id IS NOT NULL AS undone
         FROM receipts r JOIN expenses e ON e.chat_id=r.chat_id AND e.id=r.expense_id
         LEFT JOIN reversals reversal ON reversal.chat_id=e.chat_id AND reversal.expense_id=e.id
         WHERE r.chat_id={scope.chat_id} AND r.id={id}"
    )
    .select_one_as()
    .await
}

pub(super) async fn renew(scope: &Scope, part: &mut Reply, send_until: i64) -> Result<bool> {
    let (target, payload) = match part {
        Reply::Found { target, .. } => (target, "null".to_owned()),
        Reply::Photo { target, id } => (target, id.to_string()),
        _ => return Ok(false),
    };
    let expires = wall_now() + 86_400;
    let Some(row) = db::query!(
        "UPDATE drafts SET payload=coalesce(payload,{payload}),access_epoch={scope.access_epoch},version=version+1,
              status='pending',expires_at={expires}
         WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
           AND actor_id={scope.actor_id} AND purpose='receipt_menu' AND reply_message_id IS NULL
           AND status IN ('pending','expired') AND access_epoch<={scope.access_epoch}
           AND (access_epoch<{scope.access_epoch} OR expires_at<={send_until})
           AND NOT EXISTS (SELECT 1 FROM buttons WHERE chat_id={scope.chat_id} AND draft_id={target.id})
         RETURNING version"
    )
    .update_returning()
    .await?
    else {
        return Ok(false);
    };
    target.version = row.try_get("version")?;
    Ok(true)
}

pub(super) async fn failed(scope: &Scope, part: &Reply) -> Result<()> {
    if let Reply::Review { target } | Reply::Edit { target } = part {
        db::query!(
            "UPDATE drafts SET status='superseded',payload=NULL
            WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
            AND actor_id={scope.actor_id} AND access_epoch={scope.access_epoch} AND reply_message_id IS NULL
            AND status='pending' AND purpose IN ('intake','edit_receipt')"
        )
        .update()
        .await?;
    }
    Ok(())
}

async fn active(scope: &Scope, target: DraftRef, purpose: Purpose) -> Result<bool> {
    let now = wall_now();
    let purpose = purpose.name();
    Ok(db::query!(
        "SELECT 1 FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
        AND actor_id={scope.actor_id} AND purpose={purpose} AND access_epoch={scope.access_epoch}
        AND status='pending' AND expires_at>{now} AND reply_message_id IS NULL"
    )
    .scalar::<i64>()
    .await?
    .is_some())
}

pub(super) async fn resolve(
    scope: &Scope,
    part: &Reply,
    buttons: &mut Vec<Button>,
    permitted: [i64; 2],
    photo: &mut Option<Vec<u8>>,
) -> Result<Option<String>> {
    let mut button = |target, action, label: &str| {
        buttons.push(Button {
            target,
            action,
            label: label.to_owned(),
            permitted,
        })
    };
    let text = match *part {
        Reply::Review { target } => {
            let Some(intent) = intake::pending(scope, target).await? else {
                return Ok(None);
            };
            let Intent::Receipt {
                shop,
                items,
                total,
                date,
                category,
                currency,
                checks,
            } = &intent
            else {
                return Ok(None);
            };
            let mut lines = vec![format!(
                "Review receipt · {} · {} · {} · {} · {}",
                shop.as_deref().unwrap_or("shop unclear"),
                date.as_deref().unwrap_or("date unclear"),
                total
                    .filter(|_| currency.as_deref() == Some("EUR"))
                    .map(euros)
                    .unwrap_or_else(|| "total unclear".into()),
                currency.as_deref().unwrap_or("currency unclear"),
                category.as_deref().unwrap_or("category unclear")
            )];
            let items = items.join(", ");
            if !items.is_empty() {
                lines.push(if items.encode_utf16().count() <= 2500 {
                    format!("Items · {items}")
                } else {
                    "Too many items. Please edit the list.".into()
                });
            }
            if let Some((purchase, category)) = purchase(&intent) {
                let matches = similar(scope, &purchase, category).await?;
                if category == "personal" {
                    if matches.iter().any(|e| e.can_attach == 1) {
                        lines.push(
                            "Check the amount and date, then choose the personal purchase to attach this to.".into(),
                        );
                        for entry in matches.iter().filter(|e| e.can_attach == 1).take(10) {
                            let name = entry.shop.as_deref().unwrap_or("Purchase");
                            button(
                                target,
                                Action::AttachReceipt(entry.id),
                                &format!("Attach to #{} · {name}", entry.id),
                            );
                        }
                    } else {
                        lines.push("No matching personal purchase without a receipt. Log it first on /board, then resend the photo.".into());
                    }
                } else {
                    let separate = !matches.is_empty();
                    let save = |reservation| Action::SaveReceipt { separate, reservation };
                    if !separate {
                        button(target, save(None), "Save");
                    } else {
                        lines.push("A similar purchase is already recorded. Is this a separate purchase?".into());
                        for entry in matches.iter().filter(|e| e.can_attach == 1).take(10) {
                            button(
                                target,
                                Action::AttachReceipt(entry.id),
                                &format!("Attach to existing expense #{}", entry.id),
                            );
                        }
                        button(target, save(None), "Save as separate purchase");
                    }
                    for reservation in budget::reservations(scope, &purchase.date[..7]).await? {
                        let label = if separate {
                            "save as separate purchase"
                        } else {
                            "save receipt"
                        };
                        button(target, save(Some(reservation.id)), &reservation.label(label));
                    }
                }
            } else if checks.uncertain.contains(&Field::Currency) {
                lines.push("Only EUR receipts can be saved. Check the original currency.".into());
            } else {
                lines.push("Check the unclear fields before saving.".into());
            }
            button(target, Action::EditReceipt, "Edit");
            button(target, Action::RetakeReceipt, "Retake");
            lines.push("Nothing charged yet.".into());
            lines.join("\n")
        }
        Reply::Edit { target } => {
            if !active(scope, target, Purpose::EditReceipt).await? {
                return Ok(None);
            }
            "Reply with one field and its corrected value. Use Total, Shop, Date (YYYY-MM-DD), Currency (EUR), \
             Category (groceries or personal) or Items (comma-separated). You’ll see a fresh preview."
                .into()
        }
        Reply::Found { target, ref ids } => {
            let actions = active(scope, target, Purpose::ReceiptMenu).await?;
            let mut lines = vec![];
            for &id in ids {
                let Some(entry) = record(scope, id).await? else {
                    continue;
                };
                if entry.undone == 1 && entry.removed == 1 {
                    continue;
                }
                let n = lines.len() + 1;
                let description = entry.describe();
                if entry.removed == 1 {
                    lines.push(format!("{n}. {description} · Photo removed."));
                } else {
                    lines.push(format!("{n}. {description}"));
                    if actions {
                        if entry.undone == 1 {
                            button(
                                target,
                                Action::PreviewRemoval(id),
                                &format!("Remove photo {n} · undone purchase"),
                            );
                        } else {
                            button(target, Action::OpenReceipt(id), &format!("Open receipt {n}"));
                        }
                    }
                }
            }
            if actions && ids.len() == PAGE_SIZE && continuation(scope, target).await?.is_some() {
                button(target, Action::EarlierReceipts, "Earlier receipts");
            }
            if lines.is_empty() {
                "No matching confirmed receipts.".into()
            } else {
                lines.join("\n")
            }
        }
        Reply::Photo { target, id } => {
            let Some(entry) = record(scope, id).await?.filter(|e| e.undone == 0) else {
                return Ok(None);
            };
            let description = entry.describe();
            if entry.removed == 0 && active(scope, target, Purpose::ReceiptMenu).await? {
                button(target, Action::PreviewRemoval(id), "Remove photo");
            }
            if entry.removed == 0
                && let Some(name) = &entry.filename
                && let Ok(bytes) = storage::read(scope.chat_id, name, &entry.digest).await
            {
                *photo = Some(bytes);
                description
            } else {
                format!("Photo unavailable. {description}")
            }
        }
        Reply::Removal { target, id } => {
            let Some(entry) = record(scope, id).await? else {
                return Ok(None);
            };
            if entry.removed == 1 || !active(scope, target, Purpose::RemovePhoto).await? {
                return Ok(None);
            }
            button(target, Action::RemovePhoto(id), "Confirm removal");
            button(target, Action::KeepPhoto, "Keep photo");
            format!(
                "Remove the private photo for {}?\nThe expense and any reversal will stay. Manage Telegram copies separately.",
                entry.describe()
            )
        }
        Reply::Pending { id } => {
            let state = db::query!(
                "SELECT CASE WHEN expense_id IS NOT NULL THEN 'filed' WHEN draft_id IS NULL THEN 'reading'
                             ELSE 'review' END FROM receipts WHERE chat_id={scope.chat_id} AND id={id} AND removed=0"
            )
            .scalar::<String>()
            .await?;
            match state.as_deref() {
                Some("filed") => "This receipt was already filed. No additional charge.".into(),
                Some("reading") => "I’m already reading this receipt. Please wait for the preview.".into(),
                Some("review") => "This receipt is already awaiting review. Use the existing preview.".into(),
                _ => "That review is no longer available.".into(),
            }
        }
        Reply::Filed => "This receipt was already filed. No additional charge.".into(),
        Reply::Attached => "Photo attached to the existing expense. No additional charge.".into(),
        Reply::Retake => "The draft was discarded. Reply with a new receipt photo.".into(),
        Reply::Removed { id } => {
            let removed = db::query!(
                "SELECT filename IS NULL FROM receipts WHERE chat_id={scope.chat_id} AND id={id} AND removed=1"
            )
            .scalar::<i64>()
            .await?;
            match removed {
                Some(1) => "The private photo was removed. The expense is unchanged.".into(),
                Some(_) => "Photo access is disabled. Local file removal is pending. The expense is unchanged.".into(),
                None => return Ok(None),
            }
        }
        Reply::Kept => "Photo kept.".into(),
        Reply::NoStorage => "Private photo storage is unavailable. You can still enter the purchase manually.".into(),
        Reply::Unavailable => {
            "I couldn’t read the receipt. Please retake the photo or enter the purchase manually.".into()
        }
    };
    Ok(Some(text))
}
