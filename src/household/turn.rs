mod planning;
pub(super) use planning::answer;
pub use planning::prepare;

use super::{
    Scope, budget, calendar, decisions, goals, intake, memory,
    planning::chat,
    receipts, reminders,
    telegram::{self, Input},
    wall_now,
    worker::queue,
};
use crate::config::services::Huisie;
use laravel::{Result, db};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Notifications,
    Reminder,
    Event,
    Decision,
    Planning,
    Goals,
    Intake,
    BudgetMenu,
    Offer,
    ReceiptMenu,
    EditReceipt,
    RemovePhoto,
    NoteMenu,
    EditNote,
    ForgetNote,
}

impl Purpose {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Notifications => "notifications",
            Self::Reminder => "reminder",
            Self::Event => "event",
            Self::Decision => "decision",
            Self::Planning => "planning",
            Self::Goals => "goals",
            Self::Intake => "intake",
            Self::ReceiptMenu => "receipt_menu",
            Self::EditReceipt => "edit_receipt",
            Self::RemovePhoto => "remove_photo",
            Self::BudgetMenu => "budget_menu",
            Self::Offer => "offer",
            Self::NoteMenu => "note_menu",
            Self::EditNote => "edit_note",
            Self::ForgetNote => "forget_note",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    OptIn,
    OptOut,
    Reminder(reminders::Action),
    Decision(decisions::Action),
    Planning(chat::Action),
    Goals(goals::Action),
    EventOnly,
    AddBoth,
    ChangeEvent,
    RecheckEvent,
    ReconcileEvent(i64),
    Remember,
    EditNote,
    SkipNote,
    OpenNote,
    CorrectNote,
    SaveReceipt { separate: bool, reservation: Option<i64> },
    AttachReceipt(i64),
    RetakeReceipt,
    EditReceipt,
    OpenReceipt(i64),
    EarlierReceipts,
    PreviewRemoval(i64),
    RemovePhoto(i64),
    KeepPhoto,
    PreviewForget,
    Forget,
    KeepNote,
    ConfirmExpense,
    UseReservation(i64),
    UndoExpense,
    ShowPurchases(Option<i64>),
    ProposeHold,
    PlanDinner,
}

impl Action {
    fn purpose(self) -> Purpose {
        match self {
            Self::OptIn | Self::OptOut => Purpose::Notifications,
            Self::Reminder(_) => Purpose::Reminder,
            Self::Decision(_) => Purpose::Decision,
            Self::Planning(_) => Purpose::Planning,
            Self::Goals(action) => action.purpose(),
            Self::EventOnly | Self::AddBoth | Self::ChangeEvent | Self::RecheckEvent | Self::ReconcileEvent(_) => {
                Purpose::Event
            }
            Self::Remember | Self::EditNote | Self::SkipNote | Self::ConfirmExpense | Self::UseReservation(_) => {
                Purpose::Intake
            }
            Self::UndoExpense | Self::ShowPurchases(_) | Self::PlanDinner => Purpose::BudgetMenu,
            Self::ProposeHold => Purpose::Offer,
            Self::SaveReceipt { .. } | Self::AttachReceipt(_) | Self::RetakeReceipt | Self::EditReceipt => {
                Purpose::Intake
            }
            Self::OpenReceipt(_) | Self::EarlierReceipts | Self::PreviewRemoval(_) => Purpose::ReceiptMenu,
            Self::RemovePhoto(_) | Self::KeepPhoto => Purpose::RemovePhoto,
            Self::OpenNote | Self::CorrectNote | Self::PreviewForget => Purpose::NoteMenu,
            Self::Forget | Self::KeepNote => Purpose::ForgetNote,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct DraftRef {
    pub id: i64,
    pub version: i64,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Setup,
    Welcome,
    NextEvent,
    Retry,
    TryText,
    TypeAnswer,
    WhichPlan,
    DinnerPrompt,
    Memory(memory::Reply),
    Budget(budget::Reply),
    Decision(decisions::Reply),
    Planning(chat::Reply),
    Goals(goals::Reply),
    Calendar(calendar::Reply),
    Receipt(receipts::Reply),
    Reminder(reminders::Reply),
    Review {
        target: DraftRef,
        #[serde(default)]
        clarification: bool,
        #[serde(skip)]
        choices: Vec<i64>,
    },
    Notifications {
        target: DraftRef,
        choices: [Action; 2],
    },
    Preferences {
        revision: i64,
    },
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct ReplySpec {
    pub recipients: [i64; 2],
    pub parts: Vec<Part>,
}

impl ReplySpec {
    pub fn new(parts: Vec<Part>) -> Result<Self> {
        if super::home::enabled() {
            return Ok(Self {
                recipients: super::home::PARTNERS,
                parts,
            });
        }
        let config = laravel::config();
        let tg = config
            .section::<Huisie>()
            .telegram
            .as_ref()
            .ok_or_else(|| laravel::Error::msg("Missing Telegram configuration"))?;
        Ok(Self {
            recipients: [tg.a, tg.b],
            parts,
        })
    }

    pub(super) fn addressed_to(&self, scope: &Scope) -> bool {
        laravel::config()
            .section::<Huisie>()
            .telegram
            .as_ref()
            .is_some_and(|tg| scope.matches(tg) && self.recipients == [tg.a, tg.b])
    }

    pub fn setup(&self) -> bool {
        self.parts == [Part::Setup]
    }
}

pub struct Button {
    pub label: String,
    pub action: Action,
    pub target: DraftRef,
    pub permitted: [i64; 2],
}

pub struct Card {
    pub text: String,
    pub buttons: Vec<Button>,
    pub sources: ReplySpec,
    pub(super) photo: Option<Vec<u8>>,
}

pub(super) async fn delivered(scope: &Scope, message: i64) -> Result<Option<ReplySpec>> {
    let config = laravel::config();
    let Some(tg) = config.section::<Huisie>().telegram.as_ref() else {
        return Ok(None);
    };
    let rows = db::query!(
        "SELECT spec FROM effects WHERE chat_id={scope.chat_id} AND bot_id={tg.bot_id} AND access_epoch={scope.access_epoch}
            AND state='done' AND provider_ref={message} LIMIT 2"
    ).select().await?;
    let [row] = rows.as_slice() else { return Ok(None) };
    let spec: ReplySpec = serde_json::from_str(&row.try_get::<String>("spec")?)?;
    Ok(spec.addressed_to(scope).then_some(spec))
}

pub async fn handle(scope: Scope, input: Input) -> Result<Vec<ReplySpec>> {
    let config = laravel::config();
    let Some(tg) = config
        .section::<Huisie>()
        .telegram
        .as_ref()
        .filter(|tg| scope.matches(tg))
    else {
        return Ok(vec![]);
    };
    if let Input::Callback { id, .. } = &input {
        telegram::call(tg, "answerCallbackQuery", json!({"callback_query_id":id})).await;
    }
    let start = matches!(&input, Input::Command {text,..} if text.split_whitespace().next()==Some("/start"));
    if telegram::verify_group().await? != Some(scope.access_epoch) {
        return if start {
            Ok(vec![ReplySpec::new(vec![Part::Setup])?])
        } else {
            Ok(vec![])
        };
    }
    let part = match input {
        Input::Prepared(replies) => return Ok(replies),
        Input::Verified => {
            // A waiting reply delivered when access resumed already tells the group it's ready.
            if db::query!(
                "SELECT 1 FROM effects WHERE chat_id={scope.chat_id} AND bot_id={tg.bot_id}
                 AND access_epoch={scope.access_epoch} AND setup=0 AND reminder_id IS NULL
                 AND state='done' AND provider_ref IS NOT NULL LIMIT 1"
            )
            .scalar::<i64>()
            .await?
            .is_some()
            {
                return Ok(vec![]);
            }
            Part::Welcome
        }
        Input::Command { .. } if start => Part::Welcome,
        Input::Command { text, .. } if text.split_whitespace().next() == Some("/board") => {
            return chat::board();
        }
        Input::Command { text, .. } if text.trim() == "/notifications" => {
            let Some(target) = draft(&scope, 0, Purpose::Notifications, &()).await? else {
                return Ok(vec![]);
            };
            Part::Notifications {
                target,
                choices: [Action::OptIn, Action::OptOut],
            }
        }
        Input::Callback { message_id, data, .. } => {
            callback(&scope, message_id, &data).await?;
            return Ok(vec![]);
        }
        Input::Command { text, .. } if text.trim() == "/calendar" => return calendar::recovery(&scope, None).await,
        Input::Command { text, .. } if text.trim() == "/next" => Part::NextEvent,
        Input::Command { text, .. } if text.split_whitespace().next() == Some("/receipts") => {
            return receipts::command(&scope, text.trim_start_matches("/receipts").trim()).await;
        }
        Input::Command { .. } => return Ok(vec![]),
        input => return intake::handle(&scope, input).await,
    };
    Ok(vec![ReplySpec::new(vec![part])?])
}

/// Store only the proposed domain fields. A worker retry must reuse the first interpretation.
pub async fn draft(
    scope: &Scope,
    request_index: i64,
    purpose: Purpose,
    fields: &impl Serialize,
) -> Result<Option<DraftRef>> {
    let payload = serde_json::to_string(fields)?;
    let purpose = purpose.name();
    db::transaction(async |tx| {
        if !scope.is_current().await? {
            return Ok(None);
        }
        let now = wall_now();
        let expires_at = now + 86_400;
        db::query!(
            tx,
            "INSERT INTO drafts(chat_id,update_id,request_index,actor_id,access_epoch,purpose,payload,expires_at)
             SELECT chat_id,id,{request_index},actor_id,access_epoch,{purpose},{payload},{expires_at}
             FROM inbox WHERE id={scope.update_id} AND chat_id={scope.chat_id} AND actor_id={scope.actor_id}
               AND access_epoch={scope.access_epoch} AND expires_at>{now}
             ON CONFLICT(chat_id,update_id,request_index) DO NOTHING"
        )
        .insert()
        .await?;
        let row = db::query!(
            tx,
            "SELECT id,version FROM drafts WHERE chat_id={scope.chat_id} AND update_id={scope.update_id}
               AND request_index={request_index} AND actor_id={scope.actor_id} AND purpose={purpose}
               AND access_epoch={scope.access_epoch} AND status='pending' AND expires_at>{now}"
        )
        .select_one()
        .await?;
        row.map(|r| {
            Ok(DraftRef {
                id: r.try_get("id")?,
                version: r.try_get("version")?,
            })
        })
        .transpose()
    })
    .await
}

/// Verify before opening the transaction. The mutation may only do local work.
pub async fn confirm_once(
    scope: &Scope,
    target: DraftRef,
    choice: Action,
    apply: impl AsyncFnOnce() -> Result<(i64, Vec<ReplySpec>)>,
) -> Result<Option<i64>> {
    if telegram::verify_group().await? != Some(scope.access_epoch) {
        return Ok(None);
    }
    consume(scope, target, choice, apply).await
}

// Call only after Telegram membership is verified, outside the local transaction.
pub(super) async fn consume(
    scope: &Scope,
    target: DraftRef,
    choice: Action,
    apply: impl AsyncFnOnce() -> Result<(i64, Vec<ReplySpec>)>,
) -> Result<Option<i64>> {
    if choice.purpose() == Purpose::Decision {
        return Ok(None);
    }
    let action = serde_json::to_string(&choice)?;
    let purpose = choice.purpose().name();
    db::transaction(async |tx| {
        if !scope.is_current().await? {
            return Ok(None);
        }
        let now = wall_now();
        // Previously delivered purchase results carried their expense ID on an intake draft.
        let Some(row) = db::query!(
            tx,
            "SELECT status,actor_id FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id}
               AND (purpose={purpose} OR ({purpose}='budget_menu' AND purpose='intake' AND expense_id IS NOT NULL))
               AND access_epoch={scope.access_epoch} AND version={target.version} AND expires_at>{now}"
        )
        .select_one()
        .await?
        else {
            return Ok(None);
        };
        if choice.purpose() == Purpose::Notifications && row.try_get::<i64>("actor_id")? != scope.actor_id {
            return Ok(None);
        }
        if row.try_get::<String>("status")? == "consumed" {
            return db::query!(
                tx,
                "SELECT result_id FROM confirmations WHERE chat_id={scope.chat_id} AND draft_id={target.id}
                   AND version={target.version} AND action={action}"
            )
            .scalar()
            .await;
        }
        if leased_callback(scope, None).await? != Some((target, choice)) {
            return Ok(None);
        }
        let changed = db::query!(
            tx,
            "UPDATE drafts SET status='consumed' WHERE chat_id={scope.chat_id} AND id={target.id}
               AND version={target.version} AND status='pending' AND expires_at>{now}"
        )
        .update()
        .await?;
        if changed != 1 {
            return Ok(None);
        }
        let (result_id, replies) = apply().await?;
        db::query!(
            tx,
            "INSERT INTO confirmations(chat_id,draft_id,version,action,actor_id,result_id)
             VALUES ({scope.chat_id},{target.id},{target.version},{action},{scope.actor_id},{result_id})"
        )
        .insert()
        .await?;
        db::query!(
            tx,
            "UPDATE drafts SET payload=NULL WHERE chat_id={scope.chat_id} AND id={target.id}"
        )
        .update()
        .await?;
        queue(
            scope,
            &format!("confirmation:{}:{}", target.id, target.version),
            &replies,
        )
        .await?;
        Ok(Some(result_id))
    })
    .await
}

// Resolve only the tap in this worker's live inbox lease, inside the mutation transaction.
pub(super) async fn leased_callback(
    scope: &Scope,
    expected: Option<(i64, &str)>,
) -> Result<Option<(DraftRef, Action)>> {
    if scope.inbox_attempt.is_none() || !scope.is_current().await? {
        return Ok(None);
    }
    let payload: Option<String> = db::query!(
        "SELECT payload FROM inbox WHERE chat_id={scope.chat_id} AND id={scope.update_id} AND payload IS NOT NULL"
    )
    .scalar()
    .await?;
    let Some(Input::Callback { message_id, data, .. }) = payload.as_deref().and_then(|s| serde_json::from_str(s).ok())
    else {
        return Ok(None);
    };
    if expected.is_some_and(|tap| tap != (message_id, data.as_str())) {
        return Ok(None);
    }
    let Some(row) = db::query!(
        "SELECT b.action,b.draft_id,b.version FROM buttons b JOIN drafts d
           ON d.chat_id=b.chat_id AND d.id=b.draft_id AND d.version=b.version
           AND d.reply_message_id=b.message_id AND d.access_epoch=b.access_epoch
         WHERE b.chat_id={scope.chat_id} AND b.access_epoch={scope.access_epoch}
           AND b.message_id={message_id} AND b.token={data} AND {scope.actor_id} IN (b.permitted_a,b.permitted_b)"
    )
    .select_one()
    .await?
    else {
        return Ok(None);
    };
    let target = DraftRef {
        id: row.try_get("draft_id")?,
        version: row.try_get("version")?,
    };
    Ok(Some((target, serde_json::from_str(&row.try_get::<String>("action")?)?)))
}

async fn callback(scope: &Scope, message_id: i64, data: &str) -> Result<()> {
    let pending = db::transaction(async |_| {
        let Some((target, action)) = leased_callback(scope, Some((message_id, data))).await? else {
            return Ok(None);
        };
        match action {
            Action::OptIn | Action::OptOut => {
                consume(scope, target, action, async || {
                    set_notification_preference(scope, action == Action::OptIn).await
                })
                .await?;
            }
            Action::EventOnly
            | Action::AddBoth
            | Action::ChangeEvent
            | Action::RecheckEvent
            | Action::ReconcileEvent(_) => {
                let operation = Box::pin(calendar::reserve(scope, target, action)).await?;
                return Ok(operation
                    .filter(|_| action != Action::ChangeEvent)
                    .map(|id| (id, target, action)));
            }
            Action::Reminder(_) | Action::Decision(_) => return Ok(Some((target.id, target, action))),
            Action::Planning(chat::Action::CheckDates) => return Ok(Some((target.id, target, action))),
            Action::Planning(choice) => Box::pin(chat::callback(scope, target, choice)).await?,
            Action::Goals(choice) => Box::pin(goals::callback(scope, target, choice)).await?,
            Action::OpenNote => memory::open(scope, target).await?,
            Action::SaveReceipt { .. }
            | Action::AttachReceipt(_)
            | Action::RetakeReceipt
            | Action::EditReceipt
            | Action::OpenReceipt(_)
            | Action::EarlierReceipts
            | Action::PreviewRemoval(_)
            | Action::RemovePhoto(_)
            | Action::KeepPhoto => Box::pin(receipts::callback(scope, target, action)).await?,
            Action::ShowPurchases(before) => budget::show_purchases(scope, target, before).await?,
            Action::PlanDinner | Action::ProposeHold => Box::pin(budget::choose(scope, target, action)).await?,
            Action::ConfirmExpense | Action::UseReservation(_) | Action::UndoExpense => {
                budget::confirm(scope, target, action).await?;
            }
            Action::Remember
            | Action::EditNote
            | Action::SkipNote
            | Action::CorrectNote
            | Action::PreviewForget
            | Action::Forget
            | Action::KeepNote => {
                consume(scope, target, action, async || {
                    memory::apply(scope, target, action).await
                })
                .await?;
            }
        }
        Ok(None)
    })
    .await?;
    if let Some((id, target, action)) = pending {
        match action {
            Action::Planning(chat::Action::CheckDates) => Box::pin(chat::check_dates(scope, target)).await?,
            Action::Decision(choice) => {
                Box::pin(decisions::callback(scope, target, choice)).await?;
            }
            Action::Reminder(choice) => {
                Box::pin(reminders::callback(scope, id, choice)).await?;
            }
            _ => {
                Box::pin(calendar::resume(scope, id, action)).await?;
            }
        }
    }
    Ok(())
}

async fn set_notification_preference(scope: &Scope, enabled: bool) -> Result<(i64, Vec<ReplySpec>)> {
    let enabled = i64::from(enabled);
    db::query!(
        "UPDATE drafts SET status='superseded',payload=NULL WHERE chat_id={scope.chat_id}
           AND actor_id={scope.actor_id} AND purpose='notifications' AND status='pending'"
    )
    .update()
    .await?;
    let revision = db::query!(
        "UPDATE household SET opt_in_a=CASE WHEN partner_a={scope.actor_id} THEN {enabled} ELSE opt_in_a END,
           opt_in_b=CASE WHEN partner_b={scope.actor_id} THEN {enabled} ELSE opt_in_b END,
           preference_version=preference_version+1
         WHERE chat_id={scope.chat_id} AND access_epoch={scope.access_epoch} RETURNING preference_version"
    )
    .update_returning()
    .await?
    .ok_or_else(|| laravel::Error::msg("Household disappeared"))?
    .try_get("preference_version")?;
    Ok((revision, vec![ReplySpec::new(vec![Part::Preferences { revision }])?]))
}

/// Check the group before reading any referenced record.
pub async fn render(scope: &Scope, reply: &ReplySpec) -> Result<Option<Card>> {
    let config = laravel::config();
    let Some(tg) = config.section::<Huisie>().telegram.as_ref() else {
        return Ok(None);
    };
    if !reply.addressed_to(scope) {
        return Ok(None);
    }
    if !reply.setup() {
        if telegram::verify_group().await? != Some(scope.access_epoch) {
            return Ok(None);
        }
        for part in &reply.parts {
            if let Part::Notifications { target, .. } = part {
                let now = wall_now();
                db::query!(
                    "UPDATE drafts SET access_epoch={scope.access_epoch},version=version+1,reply_message_id=NULL
                     WHERE chat_id={scope.chat_id} AND id={target.id} AND purpose='notifications'
                       AND actor_id={scope.actor_id} AND status='pending' AND expires_at>{now}
                       AND access_epoch<{scope.access_epoch} AND EXISTS (
                          SELECT 1 FROM household WHERE chat_id={scope.chat_id} AND access_epoch={scope.access_epoch}
                             AND proof_a=1 AND proof_b=1
                             AND partner_a={tg.a} AND partner_b={tg.b} AND bot_id={tg.bot_id})"
                )
                .update()
                .await?;
            }
        }
    }
    resolve(scope, reply).await
}

/// Local reads only. Resolve the same references again under the write lock immediately before sending.
pub(super) async fn resolve(scope: &Scope, reply: &ReplySpec) -> Result<Option<Card>> {
    let config = laravel::config();
    let Some(tg) = config.section::<Huisie>().telegram.as_ref() else {
        return Ok(None);
    };
    let mut sources = reply.clone();
    let notice = if tg.demo_admin {
        "Rehearsal only. As an admin I receive ordinary group messages and ignore them. Please use fictional examples.\n\n"
    } else {
        ""
    };
    if reply.setup() {
        let setup = telegram::setup(tg)
            .await?
            .filter(|(epoch, _)| *epoch == scope.access_epoch);
        return Ok(setup.map(|(_, prompt)| Card {
            text: format!("{notice}{prompt}"),
            buttons: vec![],
            photo: None,
            sources,
        }));
    }
    if !scope.is_current().await? {
        return Ok(None);
    }
    let mut text: Vec<String> = vec![];
    let mut buttons = vec![];
    let mut photo = None;
    let combined = sources.parts.iter().any(|part| matches!(part, Part::Budget(_)));
    for mut part in std::mem::take(&mut sources.parts) {
        match &mut part {
            Part::Setup => return Ok(None),
            Part::Welcome => text.push(format!(
                "{notice}You’re both verified. Reply to a Huisie message with text, a voice note or a photo. \
                 Use /next for the next calendar event or /notifications for suggestions. Open /board to plan your goals."
            )),
            Part::NextEvent => text.push("I couldn’t check the shared calendar. Try /next again in a moment.".into()),
            Part::Retry => text.push("I couldn’t finish. Check the latest result before trying again.".into()),
            Part::TryText => text.push("I couldn’t read that clearly. Please reply in text.".into()),
            Part::TypeAnswer => text.push("Please reply in text to my original question. Your draft hasn’t changed.".into()),
            Part::WhichPlan => text.push("Which plan do you mean? Reply to its original card or name the plan and dates.".into()),
            Part::DinnerPrompt => text.push("Reply with the dinner date, start and end times, place and guest count. Include a shopping reminder if you’d like one.".into()),
            Part::Budget(reply) => {
                let Some(message) = budget::resolve(scope, reply, &mut buttons, sources.recipients).await? else {
                    continue;
                };
                text.push(message);
            }
            Part::Planning(reply) => {
                if let Some(message)=Box::pin(chat::resolve(scope,reply,&mut buttons,sources.recipients)).await? {
                    text.push(message);
                }
            }
            Part::Goals(reply) => {
                let Some(message) = Box::pin(goals::resolve(scope, reply, &mut buttons, sources.recipients)).await?
                else {
                    continue;
                };
                text.push(message);
            }
            Part::Decision(reply) => {
                let Some(message) =
                    Box::pin(decisions::resolve(scope, reply, &mut buttons, sources.recipients)).await?
                else {
                    continue;
                };
                text.push(message);
            }
            Part::Calendar(reply) => {
                let Some(message) = calendar::resolve(scope, reply, &mut buttons, sources.recipients).await? else {
                    continue;
                };
                text.push(message);
            }
            Part::Reminder(reply) => {
                let Some(message) =
                    Box::pin(reminders::resolve(scope, reply, &mut buttons, sources.recipients)).await?
                else {
                    continue;
                };
                text.push(message);
            }
            Part::Receipt(reply) => {
                let Some(message) =
                    receipts::resolve(scope, reply, &mut buttons, sources.recipients, &mut photo).await?
                else {
                    continue;
                };
                text.push(message);
            }
            Part::Memory(reply) => {
                let Some(message) = memory::resolve(scope, reply, &mut buttons, sources.recipients, combined).await?
                else {
                    continue;
                };
                text.push(message);
            }
            Part::Review { target, choices, .. } => {
                let Some(review) = intake::review(scope, *target, choices).await? else {
                    continue;
                };
                text.push(review);
            }
            Part::Notifications { target, choices } => {
                let now = wall_now();
                let Some(version) = db::query!(
                    "SELECT version FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id}
                       AND actor_id={scope.actor_id} AND purpose='notifications' AND access_epoch={scope.access_epoch}
                       AND status='pending' AND expires_at>{now}"
                )
                .scalar()
                .await?
                else {
                    continue;
                };
                target.version = version;
                text.push(
                    "Would you like proactive suggestions? Each partner opts in separately. \
                     Change your choice with /notifications."
                        .into(),
                );
                for &action in choices.iter() {
                    let label = match action {
                        Action::OptIn => "Enable for me",
                        Action::OptOut => "Disable for me",
                        _ => return Ok(None),
                    };
                    buttons.push(Button {
                        label: label.into(),
                        action,
                        target: *target,
                        permitted: [scope.actor_id; 2],
                    });
                }
            }
            Part::Preferences { revision } => {
                let Some(row) = db::query!(
                    "SELECT preference_version,opt_in_a,opt_in_b FROM household WHERE chat_id={scope.chat_id}"
                )
                .select_one()
                .await?
                else {
                    return Ok(None);
                };
                *revision = row.try_get("preference_version")?;
                let a = row.try_get::<i64>("opt_in_a")? == 1;
                let b = row.try_get::<i64>("opt_in_b")? == 1;
                text.push(
                    if a && b {
                        "Both partners opted in to proactive suggestions. Use /notifications to change your choice."
                    } else if (scope.actor_id == tg.a && a) || (scope.actor_id == tg.b && b) {
                        "You opted in. Suggestions will start after both partners opt in with /notifications."
                    } else {
                        "You opted out. Proactive suggestions are off."
                    }
                    .into(),
                );
            }
        }
        sources.parts.push(part);
    }
    Ok((!text.is_empty()).then(|| Card {
        text: text.join("\n\n"),
        buttons,
        photo,
        sources,
    }))
}
