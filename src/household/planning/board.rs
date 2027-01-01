use super::super::{PartnerNames, home, worker};
use super::*;
use crate::config::services::Huisie;
use laravel::Result;
use serde_json::{Value, json};
use turn::{DraftRef, Purpose};

pub(crate) async fn view(scope: &Scope) -> Result<Value> {
    db::transaction(async |_| snapshot(scope).await).await
}

async fn display_ledger(scope: &Scope) -> Result<(ledger::Ledger, PartnerNames)> {
    let mut l = ledger::read(scope).await?;
    let names = scope.names().await?;
    l.checked_by = l.checked_by.map(|role| names.label(&role).to_owned());
    for card in &mut l.state.cards {
        if let Some(owner) = &mut card.owner {
            *owner = names.label(owner).to_owned();
        }
    }
    Ok((l, names))
}

async fn snapshot(scope: &Scope) -> Result<Value> {
    let (l, names) = display_ledger(scope).await?;
    let config = laravel::config();
    let settings = config.section::<Huisie>();
    let plan = forecast::baseline(&l.state).map_err(|_| unavailable())?;
    let period = &l.state.today[..7];
    let now = wall_now();
    let partners = turn::ReplySpec::new(vec![])?.recipients;
    let mut options = vec![];
    for row in db::query!(
        "SELECT id,goal_id,label,proposed,created_at,author FROM plan_options
            WHERE chat_id={scope.chat_id} ORDER BY id DESC"
    )
    .select()
    .await?
    {
        let edit: Edit = serde_json::from_str(&row.try_get::<String>("proposed")?)?;
        options.push(
            json!({"id":row.try_get::<i64>("id")?,"goal":row.try_get::<i64>("goal_id")?,
                "label":row.try_get::<String>("label")?,"edit":edit,"created":row.try_get::<i64>("created_at")?,
                "author":names.actor(row.try_get("author")?,partners)}),
        );
    }
    let mut reviews = vec![];
    for row in db::query!(
        "SELECT p.*,
            (SELECT count(*) FROM votes v WHERE v.chat_id=p.chat_id AND v.proposal_id=p.proposal_id
                AND v.version=p.version) AS approvals,
            EXISTS(SELECT 1 FROM votes v WHERE v.chat_id=p.chat_id AND v.proposal_id=p.proposal_id
                AND v.version=p.version AND v.actor_id={scope.actor_id}) AS voted
        FROM proposals p WHERE chat_id={scope.chat_id} AND status='open' AND expires_at>{now} AND period>={period}
        AND access_epoch={scope.access_epoch} AND json_type(details,'$.kind.household')='object' ORDER BY proposal_id DESC"
    ).select().await? {
        let change: decisions::Change = serde_json::from_str(&row.try_get::<String>("details")?)?;
        let decisions::Kind::Household(edit) = change.kind else { continue };
        let impact: Impact = serde_json::from_str(&row.try_get::<String>("impact")?)?;
        reviews.push(json!({
            "id": row.try_get::<i64>("proposal_id")?,
            "version": row.try_get::<i64>("version")?,
            "title": change.purpose,
            "edit": edit,
            "message": names.review(&impact.message),
            "allowed": impact.allowed,
            "stale": l.revision != impact.basis,
            "expires": row.try_get::<i64>("expires_at")? - now + domain_now(),
            "votes": row.try_get::<i64>("approvals")?,
            "voted": row.try_get::<i64>("voted")? == 1,
        }));
    }
    for option in &mut options {
        if let Some(review) = reviews.iter().find(|r| r["edit"] == option["edit"]) {
            option["review"] = review["id"].clone();
        }
    }
    let mut history = vec![];
    for row in db::query!(
        "SELECT n.wording,d.applied_at,json_extract(p.details,'$.purpose') AS purpose FROM decisions d JOIN proposals p
            ON p.chat_id=d.chat_id AND p.proposal_id=d.proposal_id AND p.version=d.version JOIN notes n
            ON n.chat_id=d.chat_id AND n.approved_decision_id=d.proposal_id WHERE d.chat_id={scope.chat_id}
            ORDER BY d.applied_at DESC, d.proposal_id DESC LIMIT 12"
    )
    .select()
    .await?
    {
        history.push(json!({
            "date": row.try_get::<i64>("applied_at")?,
            "title": row.try_get::<String>("purpose")?,
            "text": names.decision(&row.try_get::<String>("wording")?),
        }));
    }
    let planned: BTreeMap<_, _> = l
        .state
        .cards
        .iter()
        .filter(|c| c.rule.status == Stage::Active)
        .map(|c| (c.rule.id, payday::planned(&l.state, c)))
        .collect();
    Ok(
        json!({"partner":names.actor(scope.actor_id,partners),"slot":if partners[0]==scope.actor_id{"a"}else{"b"},
            "names":names,"calendar":settings.calendar.is_some() || settings.playground.is_some(),"telegram":settings.telegram.is_some(),"agent":home::agent(),"available":l.state.available(),
            "ledger":l,"plan":plan,"planned":planned,"reviews":reviews,"history":history,"expenses":l.expenses,"options":options}),
    )
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Preview {
    Check { amount: i64, reservation: Option<i64> },
    PurchaseDraft { reference: String },
    Timeline { reference: String },
    Compare { edit: Edit, alongside: Option<Box<Edit>> },
    Ceiling { rule: Rule, cushion: Option<i64> },
    Dates { start: String, end: String },
    Next,
}

pub(crate) async fn preview(scope: &Scope, request: Preview) -> Result<Value> {
    if let Preview::PurchaseDraft { reference } | Preview::Timeline { reference } = &request {
        if !home::agent() || !scope.is_current().await? {
            laravel::abort!(404);
        }
        let payload = super::super::alerts::preview_context(reference).await?;
        if matches!(request, Preview::PurchaseDraft { .. }) {
            let draft = payload.as_deref().and_then(assistant::purchase_draft);
            return Ok(json!({"draft":draft}));
        }
        return db::transaction(async |_| {
            let (l, _) = display_ledger(scope).await?;
            let Some((edit, earlier)) = payload
                .as_deref()
                .and_then(|p| assistant::timeline_edits(p, &l.revision))
            else {
                return Ok(
                    json!({"error":"That preview expired or the plan changed. Ask Huisie for a fresh timeline."}),
                );
            };
            let alongside = earlier.as_ref().and_then(|old| l.trial(old).ok());
            Ok(match l.trial(&edit) {
                Ok(comparison) => {
                    json!({"comparison":comparison,"revision":l.revision,"edit":edit,"alongside":alongside})
                }
                Err(message) => json!({"error":message}),
            })
        })
        .await;
    }
    if let Preview::Next = request {
        if !home::enabled() {
            laravel::abort!(404);
        }
        let event = super::super::calendar::next_message()
            .await
            .unwrap_or_else(|_| json!({"text":"Couldn’t read the shared calendar. Try again later."}));
        return Ok(json!({"event":event}));
    }
    if let Preview::Dates { start, end } = request {
        if !valid_date(&start) || !valid_date(&end) || end < start {
            laravel::abort!(422);
        }
        let text = super::super::calendar::travel_dates(scope, &start, &end)
            .await
            .unwrap_or_else(|_| "Dates unknown. I couldn’t check the family calendar.".into());
        return Ok(json!({"availability":text}));
    }
    db::transaction(async |_| {
        let (l, _) = display_ledger(scope).await?;
        let result = match &request {
            Preview::Check { amount, reservation } => l
                .purchase(*amount, *reservation)
                .map(|p| json!({"purchase":p,"revision":l.revision})),
            Preview::Ceiling { rule, cushion } => forecast::holiday_ceiling(&l.state, rule, *cushion)
                .map(|amount| json!({"ceiling":amount,"revision":l.revision})),
            Preview::Compare { edit, alongside } => l.trial(edit).and_then(|trial| {
                let other = alongside.as_ref().map(|edit| l.trial(edit)).transpose()?;
                Ok(json!({"comparison":trial,"alongside":other,"revision":l.revision}))
            }),
            _ => unreachable!(),
        };
        Ok(result.unwrap_or_else(|message| json!({"error":message})))
    })
    .await
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Write {
    Demo { enabled: bool },
    Save { entry: Entry },
    Submit { edit: Edit, replaces: Option<DraftRef> },
    Vote { target: DraftRef, approve: bool },
    Discuss { option: i64 },
}

pub(super) async fn source(scope: &mut Scope, request: &str) -> Result<bool> {
    // Locally generated actions share the inbox audit trail. Telegram update IDs are positive.
    let now = wall_now();
    let expires = now + 86400;
    let Some(row) = db::query!(
        "INSERT INTO inbox(chat_id,bot_id,update_id,actor_id,access_epoch,state,expires_at)
        SELECT chat_id,bot_id,min(0,coalesce((SELECT min(update_id) FROM inbox WHERE chat_id=h.chat_id AND bot_id=h.bot_id),0))-1,
            {scope.actor_id},access_epoch,'done',{expires} FROM household h
        WHERE chat_id={scope.chat_id} AND access_epoch={scope.access_epoch} AND proof_a AND proof_b
        AND {scope.actor_id} IN (partner_a,partner_b)
        AND NOT EXISTS (SELECT 1 FROM board_requests WHERE chat_id=h.chat_id AND actor_id={scope.actor_id} AND request_id={request})
        RETURNING id"
    ).insert_returning().await? else {return Ok(false)};
    scope.update_id = row.try_get("id")?;
    db::query!(
        "INSERT INTO board_requests(chat_id,actor_id,request_id,inbox_id) VALUES(
        {scope.chat_id},{scope.actor_id},{request},{scope.update_id})"
    )
    .insert()
    .await?;
    Ok(true)
}

pub(crate) async fn write(actor: Scope, request: &str, revision: &str, operation: Write) -> Result<Value> {
    if !(16..=80).contains(&request.len()) || !request.bytes().all(|v| v.is_ascii_alphanumeric() || v == b'-') {
        laravel::abort!(422);
    }
    db::transaction_with_attempts(3, async |_| change(actor, request, revision, &operation).await).await
}

async fn change(mut scope: Scope, request: &str, revision: &str, operation: &Write) -> Result<Value> {
    use decisions::VoteResult;
    if !matches!(operation, Write::Demo { .. }) && (revision.starts_with("demo-") || demo::active().await?) {
        return Ok(json!({"error":"Demo figures are read-only. End the demo on the board to enter real finances."}));
    }
    if !source(&mut scope, request).await? {
        return Ok(json!({"error":"That request was already handled or access has changed. Refresh the board."}));
    }
    if let Write::Demo { enabled } = operation {
        if revision != ledger::read(&scope).await?.revision || !demo::switch(*enabled).await? {
            return Ok(
                json!({"error":"Demo figures are only available on an empty private board. Refresh to see the current plan."}),
            );
        }
        return Ok(
            json!({"message": if *enabled {"Both partners can try the fictional plan."} else {"Demo ended for both partners. No figures were saved."}}),
        );
    }
    if let Write::Vote { target, approve } = operation {
        let result = Box::pin(decisions::board_vote(&scope, *target, *approve)).await?;
        let message = match result {
            VoteResult::Applied => "Both approved. The plan is now in effect.",
            VoteResult::Pending => "One of two approvals. The agreed plan is unchanged.",
            VoteResult::Declined => "Declined. The agreed plan is unchanged.",
            VoteResult::Refreshed => "The figures changed. Both partners need to review again.",
            _ => "This version is no longer available.",
        };
        return Ok(json!({"message":message}));
    }
    let l = ledger::read(&scope).await?;
    if revision != l.revision
        && !matches!(
            operation,
            Write::Save {
                entry: Entry::Idea { saved_check: None, .. }
            }
        )
    {
        return Ok(json!({"error":"The household figures changed. Review the latest numbers before trying again."}));
    }
    let mut saved = None;
    let (message, replies) = match operation {
        Write::Submit { edit, replaces } => {
            let trial = match l.trial(edit) {
                Err(e) => return Ok(json!({"error":e})),
                Ok(trial) => trial,
            };
            if !trial.allowed {
                return Ok(
                    json!({"error":trial.after.blocked.or(trial.after.missing).unwrap_or_else(||"This option needs changes.".into())}),
                );
            }
            let change = edit.change(&l.state.today);
            // Both partners may open the same saved option before either submits it.
            if home::enabled() && replaces.is_none() && matches!(edit, Edit::Holiday { .. }) {
                let details = serde_json::to_string(&change)?;
                let now = wall_now();
                if db::query!(
                    "SELECT 1 FROM proposals WHERE chat_id={scope.chat_id} AND access_epoch={scope.access_epoch}
                    AND status='open' AND expires_at>{now} AND details={details} LIMIT 1"
                )
                .scalar::<i64>()
                .await?
                .is_some()
                {
                    return Ok(
                        json!({"message":"This option is already in Decisions. Open the existing review to approve it together."}),
                    );
                }
            }
            let reply = if let Some(target) = replaces {
                let Some(updated) = Box::pin(decisions::revise(&scope, *target, change)).await? else {
                    return Ok(
                        json!({"error":"Your partner changed or closed this review. Save your option separately or refresh to compare."}),
                    );
                };
                updated
            } else {
                let target = turn::draft(&scope, 0, Purpose::Decision, &())
                    .await?
                    .ok_or_else(unavailable)?;
                Box::pin(decisions::open(&scope, target, change)).await?
            };
            if home::enabled()
                && let Some(tg) = &laravel::config().section::<Huisie>().telegram
            {
                super::super::alerts::review(tg, scope.update_id).await?;
            }
            ("Sent for review. Both approvals are needed.".to_string(), vec![reply])
        }
        Write::Save { entry } => {
            if let Err(message) = entry.check(&l) {
                return Ok(json!({"error":message}));
            }
            let target = turn::draft(&scope, 0, Purpose::Planning, &())
                .await?
                .ok_or_else(unavailable)?;
            let action = "board";
            let (id, replies) = Box::pin(entry.save(&scope, target, action, &l)).await?;
            db::query!(
                "INSERT INTO confirmations(chat_id,draft_id,version,action,actor_id,result_id)
                    VALUES({scope.chat_id},{target.id},{target.version},{action},{scope.actor_id},{id})"
            )
            .insert()
            .await?;
            db::query!(
                "UPDATE drafts SET payload=NULL,status='consumed' WHERE chat_id={scope.chat_id} AND id={target.id}"
            )
            .update()
            .await?;
            saved = Some(id);
            (entry.description(&l), replies)
        }
        Write::Discuss { option } => {
            if home::enabled() {
                return Ok(json!({"error":"Share the saved comparison on your private board."}));
            }
            let Some(text) =
                db::query!("SELECT proposed FROM plan_options WHERE chat_id={scope.chat_id} AND id={option}")
                    .scalar::<String>()
                    .await?
            else {
                laravel::abort!(404)
            };
            let edit: Edit = serde_json::from_str(&text)?;
            let reply = chat::comparison(&scope, 0, edit).await?;
            ("Comparison queued for the shared chat.".into(), vec![reply])
        }
        Write::Vote { .. } | Write::Demo { .. } => unreachable!(),
    };
    worker::queue(&scope, &format!("board:{}", scope.update_id), &replies).await?;
    Ok(json!({"message":message,"saved":saved}))
}

// Save a quoted option and its alternative as one action, even if both partners tap the button.
pub(super) async fn save_options(scope: Scope, message: i64, revision: &str, options: &[Edit]) -> Result<Value> {
    db::transaction_with_attempts(3, async |_| {
        let request = format!("telegram-option-{message:016}");
        if db::query!("SELECT 1 FROM board_requests WHERE chat_id={scope.chat_id} AND request_id={request}")
            .scalar::<i64>()
            .await?
            .is_some()
        {
            return Ok(json!({"error":"Already saved. Open Goals to resume this comparison."}));
        }
        let mut goal = 0;
        let mut saved = 0;
        for (index, edit) in options.iter().enumerate() {
            let mut edit = edit.clone();
            let Edit::Holiday { rule, .. } = &mut edit else {
                return Err(unavailable());
            };
            if index > 0 {
                rule.id = goal;
            }
            let amount = euros(rule.target.ok_or_else(unavailable)?);
            let date = rule
                .travel_start
                .as_ref()
                .or(rule.deadline.as_ref())
                .ok_or_else(unavailable)?;
            let entry = Entry::Option {
                label: format!("{amount} · {date}"),
                edit,
            };
            let l = ledger::read(&scope).await?;
            if index == 0 && l.revision != revision {
                return Ok(
                    json!({"error":"The figures changed. Tap Show why to check the latest numbers before saving."}),
                );
            }
            if let Err(message) = entry.check(&l) {
                if index == 0 {
                    return Ok(json!({"error":message}));
                }
                return Err(unavailable());
            }
            let key = if index == 0 {
                request.clone()
            } else {
                format!("{request}-{index}")
            };
            let result = Box::pin(change(scope, &key, &l.revision, &Write::Save { entry })).await?;
            saved = result["saved"].as_i64().ok_or_else(unavailable)?;
            goal = db::query!("SELECT goal_id FROM plan_options WHERE id={saved} AND chat_id={scope.chat_id}")
                .scalar::<i64>()
                .await?
                .ok_or_else(unavailable)?;
        }
        Ok(json!({"saved":saved,"goal":goal}))
    })
    .await
}
