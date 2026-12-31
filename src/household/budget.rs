mod planning;
pub use planning::Simulation;
pub(super) use planning::{bind, choose, dinner, inquiry, link};

use super::{
    Scope, amsterdam_now, decisions, domain_now,
    intake::{self, Checks, Intent, euros, valid_date},
    telegram,
    turn::{self, Action, Button, DraftRef, Part, Purpose, ReplySpec},
    wall_now,
    worker::queue,
};
use laravel::{Result, db, time::civil::Date};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
pub struct Balance {
    pub period: String,
    pub category: &'static str,
    pub limit: Option<i64>,
    pub spent: i64,
    pub outstanding: i64,
    pub available: Option<i64>,
    pub pending: i64,
    pub revision: i64,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Preview {
        target: DraftRef,
        revision: i64,
    },
    Summary {
        target: Option<DraftRef>,
        period: String,
        expense_id: Option<i64>,
        revision: i64,
        pending: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        purpose: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        simulation: Option<Box<Simulation>>,
    },
    Purchases {
        target: DraftRef,
        before: Option<i64>,
        period: String,
        revision: i64,
    },
}

fn unavailable() -> laravel::Error {
    laravel::Error::msg("Grocery entry unavailable")
}

async fn verify(scope: &Scope) -> Result<()> {
    if !scope.is_current().await? || telegram::verify_group().await? != Some(scope.access_epoch) {
        return Err(unavailable());
    }
    Ok(())
}

pub async fn read_budget(scope: &Scope, period: &str) -> Result<Balance> {
    verify(scope).await?;
    snapshot(scope, period).await
}

// Already verified. A single statement also sees uncommitted changes in an approval transaction.
pub(super) async fn snapshot(scope: &Scope, period: &str) -> Result<Balance> {
    snapshot_with_receipts(scope, period, false).await
}

pub(super) async fn snapshot_with_receipts(scope: &Scope, period: &str, all_receipts: bool) -> Result<Balance> {
    if !valid_date(&format!("{period}-01")) {
        return Err(unavailable());
    }
    let now = wall_now();
    let month = amsterdam_now()?.strftime("%Y-%m").to_string();
    let row = db::query!(
        "SELECT b.limit_cents,coalesce(b.revision,0) AS revision,
            coalesce(b.opening_cents,0)+(SELECT coalesce(sum(amount),0) FROM confirmed_expenses
             WHERE chat_id={scope.chat_id} AND period={period} AND category='groceries') AS spent,
            (SELECT coalesce(sum(outstanding),0) FROM unspent_reservations
             WHERE chat_id={scope.chat_id} AND period={period} AND category='groceries') AS outstanding,
            (SELECT count(*) FROM drafts d JOIN receipts r ON r.chat_id=d.chat_id AND r.draft_id=d.id
             WHERE d.chat_id={scope.chat_id} AND access_epoch={scope.access_epoch}
               AND r.expense_id IS NULL AND r.removed=0 AND purpose IN ('intake','edit_receipt')
               AND status='pending' AND expires_at>{now}
               AND json_type(payload,'$.receipt')='object'
               AND ({all_receipts} OR coalesce(json_extract(payload,'$.receipt.category'),'groceries')='groceries')
               AND coalesce(substr(json_extract(payload,'$.receipt.date'),1,7),{month})={period}) AS pending
         FROM household h LEFT JOIN budgets b
           ON b.chat_id=h.chat_id AND b.period={period} AND b.category='groceries'
         WHERE h.chat_id={scope.chat_id} AND h.access_epoch={scope.access_epoch} AND h.proof_a AND h.proof_b"
    )
    .select_one()
    .await?
    .ok_or_else(unavailable)?;
    let limit = row.try_get::<Option<i64>>("limit_cents")?;
    let spent = row.try_get("spent")?;
    let outstanding = row.try_get("outstanding")?;
    let available = limit
        .map(|limit| {
            limit
                .checked_sub(spent)
                .and_then(|left| left.checked_sub(outstanding))
                .ok_or_else(unavailable)
        })
        .transpose()?;
    Ok(Balance {
        period: period.to_owned(),
        category: "groceries",
        limit,
        spent,
        outstanding,
        available,
        pending: row.try_get("pending")?,
        revision: row.try_get("revision")?,
    })
}

pub async fn record_expense(scope: &Scope, draft_id: i64) -> Result<i64> {
    bound_action(scope, Action::ConfirmExpense, draft_id).await
}

pub async fn reverse(scope: &Scope, expense_id: i64) -> Result<()> {
    bound_action(scope, Action::UndoExpense, expense_id).await?;
    Ok(())
}

async fn bound_action(scope: &Scope, choice: Action, id: i64) -> Result<i64> {
    let target = bound(scope, choice, id).await?;
    confirm(scope, target, choice).await?.ok_or_else(unavailable)
}

pub(super) async fn bound(scope: &Scope, choice: Action, id: i64) -> Result<DraftRef> {
    verify(scope).await?;
    let action = serde_json::to_string(&choice)?;
    let undo = i64::from(choice == Action::UndoExpense);
    let row = db::query!(
        "SELECT d.id,d.version FROM drafts d JOIN buttons b
           ON b.chat_id=d.chat_id AND b.draft_id=d.id AND b.version=d.version
          AND b.message_id=d.reply_message_id AND b.access_epoch=d.access_epoch
         WHERE d.chat_id={scope.chat_id} AND d.access_epoch={scope.access_epoch}
           AND b.action={action} AND {scope.actor_id} IN (b.permitted_a,b.permitted_b)
           AND CASE WHEN {undo} THEN d.expense_id ELSE d.id END={id}
         ORDER BY d.id DESC LIMIT 1"
    )
    .select_one()
    .await?
    .ok_or_else(unavailable)?;
    Ok(DraftRef {
        id: row.try_get("id")?,
        version: row.try_get("version")?,
    })
}

pub(super) async fn confirm(scope: &Scope, target: DraftRef, action: Action) -> Result<Option<i64>> {
    // Linked purchases arrive inside the verified, leased callback transaction.
    if let Action::UseReservation(id) = action {
        let now = wall_now();
        let refreshed = db::query!(
            "UPDATE drafts SET actor_id={scope.actor_id},version=version+1,reply_message_id=NULL
             WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
               AND access_epoch={scope.access_epoch} AND purpose='intake' AND status='pending' AND expires_at>{now}
               AND NOT EXISTS (SELECT 1 FROM unspent_reservations
                 WHERE chat_id={scope.chat_id} AND id={id} AND category='groceries' AND outstanding>0
                   AND period=substr(json_extract(drafts.payload,'$.expense.date'),1,7))"
        )
        .update()
        .await?;
        if refreshed == 1 {
            let target = DraftRef {
                id: target.id,
                version: target.version + 1,
            };
            let reply = ReplySpec::new(vec![Part::Budget(Reply::Preview { target, revision: 0 })])?;
            queue(scope, &format!("purchase:{}:{}", target.id, target.version), &[reply]).await?;
            return Ok(None);
        }
    }
    turn::consume(scope, target, action, async || {
        let row = db::query!(
            "SELECT payload,expense_id FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id}
             AND version={target.version} AND status='consumed'"
        )
        .select_one()
        .await?
        .ok_or_else(unavailable)?;
        if action == Action::UndoExpense {
            let id = row.try_get::<Option<i64>>("expense_id")?.ok_or_else(unavailable)?;
            return undo(scope, target, id).await;
        }
        let intent: Intent = serde_json::from_str(&row.try_get::<String>("payload")?)?;
        let purchase = Purchase::from_intent(intent).ok_or_else(unavailable)?;
        save(scope, target, action, purchase).await
    })
    .await
}

// Keep a merchant on one line and leave room for every price in a Telegram purchase list.
pub(super) fn merchant(shop: Option<String>) -> Option<String> {
    shop.filter(|name| {
        !name.trim().is_empty()
            && name.encode_utf16().count() <= 120
            && name.chars().all(|c| c.is_alphanumeric() || " .,'’-&/()+".contains(c))
    })
}

pub(super) struct Purchase {
    pub amount: i64,
    pub date: String,
    pub shop: Option<String>,
}

impl Purchase {
    fn from_intent(intent: Intent) -> Option<Self> {
        let Intent::Expense {
            amount: Some(amount),
            date: Some(date),
            category: Some(category),
            shop,
            checks,
        } = intent
        else {
            return None;
        };
        (checks.uncertain.is_empty() && category == "groceries" && amount > 0 && valid_date(&date)).then_some(Self {
            amount,
            date,
            shop,
        })
    }
}

// This only advances the version. A missing limit stays unset until both partners approve one.
pub(super) async fn advance(scope: &Scope, period: &str) -> Result<()> {
    db::query!(
        "INSERT INTO budgets(chat_id,period,category,revision)
        VALUES({scope.chat_id},{period},'groceries',1)
        ON CONFLICT(chat_id,period,category) DO UPDATE SET revision=revision+1"
    )
    .insert()
    .await?;
    Ok(())
}

// Called inside the one-shot transaction so a receipt can attach its photo before commit.
pub(super) async fn save(
    scope: &Scope,
    target: DraftRef,
    choice: Action,
    purchase: Purchase,
) -> Result<(i64, Vec<ReplySpec>)> {
    let Purchase { amount, date, shop } = purchase;
    if amount <= 0 || !valid_date(&date) {
        return Err(unavailable());
    }
    let shop = merchant(shop);
    let period = &date[..7];
    let action = serde_json::to_string(&choice)?;
    let now = domain_now();
    advance(scope, period).await?;
    let id = db::query!(
        "INSERT INTO expenses(chat_id,period,category,amount,on_date,shop,actor_id,recorded_at,draft_id,version,action)
         VALUES({scope.chat_id},{period},'groceries',{amount},{date},{shop},{scope.actor_id},{now},
                {target.id},{target.version},{action})
         RETURNING id"
    )
    .insert_returning_id()
    .await?
    .ok_or_else(unavailable)?;
    if let Action::UseReservation(reservation)
    | Action::SaveReceipt {
        reservation: Some(reservation),
        ..
    } = choice
    {
        let remaining = db::query!(
            "SELECT outstanding FROM unspent_reservations WHERE chat_id={scope.chat_id} AND id={reservation}
             AND period={period} AND category='groceries' AND outstanding>0"
        )
        .scalar::<i64>()
        .await?
        .ok_or_else(unavailable)?;
        let draw = amount.min(remaining);
        db::query!(
            "INSERT INTO draws(chat_id,expense_id,reservation_id,amount)
            VALUES({scope.chat_id},{id},{reservation},{draw})"
        )
        .insert()
        .await?;
    }
    result(scope, target, period, id).await
}

async fn undo(scope: &Scope, target: DraftRef, id: i64) -> Result<(i64, Vec<ReplySpec>)> {
    let row = db::query!(
        "SELECT e.period, r.expense_id IS NOT NULL AS undone FROM expenses e
         LEFT JOIN reversals r ON r.chat_id=e.chat_id AND r.expense_id=e.id
         WHERE e.chat_id={scope.chat_id} AND e.id={id} AND e.category='groceries'"
    )
    .select_one()
    .await?
    .ok_or_else(unavailable)?;
    // The original and an exact replay can each have a bound Undo button.
    if row.try_get::<i64>("undone")? == 1 {
        return Ok((id, vec![]));
    }
    let period: String = row.try_get("period")?;
    let now = domain_now();
    let action = serde_json::to_string(&Action::UndoExpense)?;
    db::query!(
        "INSERT INTO reversals(chat_id,expense_id,actor_id,recorded_at,draft_id,version,action)
         VALUES({scope.chat_id},{id},{scope.actor_id},{now},{target.id},{target.version},{action})"
    )
    .insert()
    .await?;
    advance(scope, &period).await?;
    result(scope, target, &period, id).await
}

pub(super) async fn result(scope: &Scope, source: DraftRef, period: &str, id: i64) -> Result<(i64, Vec<ReplySpec>)> {
    // Check the resulting aggregate before committing, including SQLite's checked integer SUM.
    let balance = snapshot(scope, period).await?;
    let target = menu(scope, -100 - source.id, period).await?;
    db::query!("UPDATE drafts SET expense_id={id} WHERE chat_id={scope.chat_id} AND id={target.id}")
        .update()
        .await?;
    let mut replies = vec![summary(target, period, Some(id))?];
    replies.extend(Box::pin(decisions::refresh(scope, &balance)).await?);
    Ok((id, replies))
}

fn menu_fields(period: &str, purpose: Option<String>) -> Intent {
    Intent::Budget {
        purpose,
        category: Some("groceries".into()),
        period: Some(period.to_owned()),
        checks: Checks::default(),
    }
}

async fn menu(scope: &Scope, index: i64, period: &str) -> Result<DraftRef> {
    turn::draft(scope, index, Purpose::BudgetMenu, &menu_fields(period, None))
        .await?
        .ok_or_else(unavailable)
}

pub(super) fn summary(target: DraftRef, period: &str, expense_id: Option<i64>) -> Result<ReplySpec> {
    ReplySpec::new(vec![Part::Budget(Reply::Summary {
        target: Some(target),
        period: period.to_owned(),
        expense_id,
        revision: 0,
        pending: 0,
        purpose: None,
        simulation: None,
    })])
}

pub(super) async fn show_purchases(scope: &Scope, target: DraftRef, before: Option<i64>) -> Result<()> {
    let now = wall_now();
    let Some(period) = db::query!(
        "SELECT json_extract(payload,'$.budget.period') FROM drafts
         WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
           AND access_epoch={scope.access_epoch} AND purpose IN ('intake','budget_menu')
           AND status='pending' AND expires_at>{now}
           AND json_type(payload,'$.budget.period')='text'"
    )
    .scalar::<String>()
    .await?
    else {
        return Ok(());
    };
    // Give each page its own message binding. Reusing the previous one would break its Undo button.
    let target = menu(scope, 0, &period).await?;
    let reply = ReplySpec::new(vec![Part::Budget(Reply::Purchases {
        target,
        before,
        period,
        revision: 0,
    })])?;
    queue(scope, &format!("purchases:{}", scope.update_id), &[reply]).await
}

impl Reply {
    fn menu(&mut self) -> Option<(&mut DraftRef, &str, Option<i64>)> {
        match self {
            Self::Summary {
                target,
                period,
                expense_id,
                ..
            } => Some((target.as_mut()?, period, *expense_id)),
            Self::Purchases { target, period, .. } => Some((target, period, None)),
            Self::Preview { .. } => None,
        }
    }
}

// Only the worker that just claimed this unsent effect can refresh its menu.
pub(super) async fn renew(scope: &Scope, reply: &mut Reply, send_until: i64) -> Result<bool> {
    let purpose = match reply {
        Reply::Summary { purpose, .. } => purpose.clone(),
        _ => None,
    };
    let Some((target, period, expense_id)) = reply.menu() else {
        return Ok(false);
    };
    let expires = wall_now() + 86_400;
    let payload = serde_json::to_string(&menu_fields(period, purpose))?;
    let Some(row) = db::query!(
        "UPDATE drafts SET purpose='budget_menu',payload={payload},access_epoch={scope.access_epoch},
            version=version+1,status='pending',expires_at={expires}
         WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
           AND actor_id={scope.actor_id} AND expense_id IS {expense_id} AND reply_message_id IS NULL
           AND status IN ('pending','expired') AND access_epoch<={scope.access_epoch}
           AND (access_epoch<{scope.access_epoch} OR expires_at<={send_until})
           AND (purpose='budget_menu' OR (purpose='intake' AND (expense_id IS NOT NULL OR
                (json_extract(payload,'$.budget.period')={period} AND json_array_length(payload,'$.budget.checks.uncertain')=0))))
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

async fn active_menu(scope: &Scope, reply: &mut Reply) -> Result<bool> {
    let Some((target, period, expense_id)) = reply.menu() else {
        return Ok(true);
    };
    let now = wall_now();
    Ok(db::query!(
        "SELECT 1 FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
           AND actor_id={scope.actor_id} AND access_epoch={scope.access_epoch} AND expense_id IS {expense_id}
           AND status='pending' AND expires_at>{now} AND reply_message_id IS NULL
           AND purpose IN ('budget_menu','intake') AND json_extract(payload,'$.budget.period')={period}
           AND json_array_length(payload,'$.budget.checks.uncertain')=0
           AND NOT EXISTS (SELECT 1 FROM buttons WHERE chat_id={scope.chat_id} AND draft_id={target.id})"
    )
    .scalar::<i64>()
    .await?
    .is_some())
}

pub(super) fn month(period: &str) -> Result<String> {
    Ok(format!("{period}-01").parse::<Date>()?.strftime("%B %Y").to_string())
}

impl Balance {
    pub(super) fn describe(&self) -> Result<String> {
        let available = match self.available {
            Some(left) if left < 0 => format!("{} shortfall", euros(left)),
            Some(left) => format!("{} available", euros(left)),
            None => "No limit yet. Would you like to set a monthly limit together?".into(),
        };
        let limit = self
            .limit
            .map(|cents| format!(" · {} limit", euros(cents)))
            .unwrap_or_default();
        let noun = if self.pending == 1 { "receipt" } else { "receipts" };
        Ok(format!(
            "{} groceries{limit}\n{} spent · {} reserved · {available}\n{} pending {noun}, excluded from spending.",
            month(&self.period)?,
            euros(self.spent),
            euros(self.outstanding),
            self.pending
        ))
    }
}

#[derive(db::FromRow)]
pub(super) struct Reservation {
    pub id: i64,
    pub purpose: String,
    outstanding: i64,
}

impl Reservation {
    pub(super) fn label(&self, action: &str) -> String {
        format!(
            "Use {} reservation #{} ({}) and {action}",
            self.purpose,
            self.id,
            euros(self.outstanding)
        )
    }
}

pub(super) async fn reservations(scope: &Scope, period: &str) -> Result<Vec<Reservation>> {
    db::query!(
        "SELECT id,purpose,outstanding FROM unspent_reservations
         WHERE chat_id={scope.chat_id} AND period={period} AND category='groceries' AND outstanding>0
         ORDER BY id"
    )
    .select_as()
    .await
}

pub(super) async fn resolve(
    scope: &Scope,
    reply: &mut Reply,
    buttons: &mut Vec<Button>,
    permitted: [i64; 2],
) -> Result<Option<String>> {
    let active = active_menu(scope, reply).await?;
    let mut button = |target, action, label: String| {
        if !active {
            return;
        }
        buttons.push(Button {
            target,
            action,
            label,
            permitted,
        })
    };
    let text = match reply {
        Reply::Preview { target, revision } => {
            let Some(purchase) = intake::pending(scope, *target).await?.and_then(Purchase::from_intent) else {
                return Ok(None);
            };
            let period = &purchase.date[..7];
            *revision = snapshot(scope, period).await?.revision;
            button(*target, Action::ConfirmExpense, "Confirm purchase".into());
            for reservation in reservations(scope, period).await? {
                button(
                    *target,
                    Action::UseReservation(reservation.id),
                    reservation.label("confirm"),
                );
            }
            let shop = merchant(purchase.shop)
                .map(|name| format!(" · Shop “{name}”"))
                .unwrap_or_default();
            format!(
                "groceries · {} · {}{shop}\nNeeds confirmation. Nothing saved.",
                euros(purchase.amount),
                purchase.date
            )
        }
        Reply::Summary {
            target,
            period,
            expense_id,
            revision,
            pending,
            purpose,
            simulation,
        } => {
            let period = period.as_str();
            let balance = snapshot(scope, period).await?;
            *revision = balance.revision;
            *pending = balance.pending;
            let mut text = balance.describe()?;
            let Some(target) = target else {
                return Ok(Some(text));
            };
            if let Some(id) = *expense_id {
                let Some(row) = db::query!(
                    "SELECT e.amount,r.expense_id IS NOT NULL AS undone,p.id AS receipt FROM expenses e
                    LEFT JOIN receipts p ON p.chat_id=e.chat_id AND p.expense_id=e.id AND p.removed=0
                    LEFT JOIN reversals r ON r.chat_id=e.chat_id AND r.expense_id=e.id
                    WHERE e.chat_id={scope.chat_id} AND e.id={id} AND e.period={period} AND e.category='groceries'"
                )
                .select_one()
                .await?
                else {
                    return Ok(None);
                };
                let photo = row.try_get::<Option<i64>>("receipt")?;
                let status = if row.try_get::<i64>("undone")? == 1 {
                    if let Some(id) = photo {
                        button(*target, Action::PreviewRemoval(id), "Remove photo".into());
                    }
                    "Undone"
                } else {
                    if let Some(id) = photo {
                        button(*target, Action::OpenReceipt(id), "Open receipt".into());
                    }
                    button(*target, Action::UndoExpense, "Undo".into());
                    "Saved"
                };
                text = format!("{status} · {} purchase\n{text}", euros(row.try_get("amount")?));
            }
            button(*target, Action::ShowPurchases(None), "Show purchases".into());
            if let Some(purpose) = purpose {
                if let Some(simulation) = simulation {
                    text.push_str(&simulation.describe(scope, &balance, purpose, &mut button).await?);
                }
                if planning::dinner(purpose) {
                    button(*target, Action::PlanDinner, "Plan dinner".into());
                }
            }
            text
        }
        Reply::Purchases {
            target,
            before,
            period,
            revision,
        } => {
            let before = *before;
            let period = period.as_str();
            *revision = snapshot(scope, period).await?.revision;
            let mut lines = vec![format!("{} grocery purchases", month(period)?)];
            let rows = db::query!(
                "SELECT id,on_date,shop,amount,(SELECT p.id FROM receipts p
                    WHERE p.chat_id=e.chat_id AND p.expense_id=e.id AND p.removed=0) AS receipt
                FROM confirmed_expenses e WHERE chat_id={scope.chat_id} AND period={period} AND category='groceries'
                  AND ({before} IS NULL OR (on_date,id)<(
                    SELECT on_date,id FROM expenses WHERE chat_id={scope.chat_id} AND id={before}
                      AND period={period} AND category='groceries'))
                ORDER BY on_date DESC,id DESC LIMIT 16"
            )
            .select()
            .await?;
            if rows.len() > 15 {
                let cursor = rows[14].try_get("id")?;
                button(*target, Action::ShowPurchases(Some(cursor)), "Earlier purchases".into());
            }
            for row in rows.iter().take(15) {
                let date: String = row.try_get("on_date")?;
                let shop = merchant(row.try_get("shop")?)
                    .map(|name| format!(" · Shop “{name}”"))
                    .unwrap_or_default();
                let amount = euros(row.try_get("amount")?);
                if let Some(id) = row.try_get::<Option<i64>>("receipt")? {
                    button(
                        *target,
                        Action::OpenReceipt(id),
                        format!("Open receipt #{} · {date} · {amount}", lines.len()),
                    );
                }
                lines.push(format!("{date} · {amount}{shop}"));
            }
            if rows.len() <= 15 {
                if let Some(opening) = db::query!(
                    "SELECT opening_date,opening_cents FROM budgets WHERE chat_id={scope.chat_id}
                     AND period={period} AND category='groceries' AND opening_cents IS NOT NULL"
                )
                .select_one()
                .await?
                {
                    let date: String = opening.try_get("opening_date")?;
                    let amount = euros(opening.try_get("opening_cents")?);
                    lines.push(format!("{date} · {amount} · Imported fictional opening"));
                } else if rows.is_empty() {
                    lines.push("No confirmed purchases.".into());
                }
            }
            lines.join("\n")
        }
    };
    if !active {
        return Ok(Some(format!(
            "{text}\nReply with a new grocery budget question to see the current purchases."
        )));
    }
    Ok(Some(text))
}
