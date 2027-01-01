//! Group discussions can preview plans. Saving an idea or option requires an explicit action.
mod replies;
mod timeline;

use super::super::{
    calendar, home,
    intake::{self, Field, Intent},
    telegram::Input,
};
use super::{
    chat::{Ask, Inquiry, Question},
    *,
};
use laravel::{Result, crypt};
use replies::*;
use serde_json::{Value, json};

const BOARD: &str = "Open the private board to record or approve changes. Nothing was changed.";
const EXPIRED: &str = "That preview expired. Resume a saved option or start a new question.";
const CLARIFY: &str = "One detail needed · Which one should I check first? Reply with a purchase, an idea or a trip.";

pub(crate) struct Answer {
    pub text: String,
    pub chart: Option<Vec<u8>>,
    pub buttons: Vec<Vec<Value>>,
    pub context: Option<String>,
    pub ask: bool,
    pub calendar: bool,
}

fn plain(text: impl Into<String>) -> Answer {
    Answer {
        text: text.into(),
        chart: None,
        buttons: vec![],
        context: None,
        ask: false,
        calendar: false,
    }
}

fn button(label: &str, action: &str) -> Value {
    json!({"text":label,"callback_data":format!("h:{action}")})
}

fn link(label: &str, target: &str) -> Value {
    json!({"text":label,"url":format!("{}{target}",laravel::url::to("/plan"))})
}

impl Answer {
    fn calendar(mut self) -> Self {
        self.calendar = true;
        self
    }

    fn row(mut self, row: Vec<Value>) -> Self {
        if !row.is_empty() {
            self.buttons.push(row);
        }
        self
    }

    fn remember(mut self, mut discussion: Discussion) -> Result<Self> {
        self.ask = discussion.prompt != Prompt::None && discussion.choices.is_empty();
        if self.ask {
            self.buttons.clear();
        }
        discussion.actions = self
            .buttons
            .iter()
            .flatten()
            .filter_map(|v| v["callback_data"].as_str().map(String::from))
            .collect();
        self.context = Some(crypt::encrypt(discussion)?);
        Ok(self)
    }
}

#[derive(Default, Serialize, Deserialize, PartialEq, Eq)]
enum Prompt {
    #[default]
    None,
    Idea,
    Purchase(String),
    Total,
    Deposit,
    DepositBy,
    Deadline,
    Start,
    End,
}

#[derive(Default, Serialize, Deserialize)]
struct Discussion {
    current: Option<Inquiry>,
    earlier: Option<Inquiry>,
    earlier_saved: bool,
    prompt: Prompt,
    choices: Vec<i64>,
    alternative: Option<(String, String)>,
    actions: Vec<String>,
    revision: String,
    saved: Option<i64>,
}

fn discussion(payload: &str) -> Option<Discussion> {
    crypt::decrypt(payload).ok().or_else(|| {
        // Replies to a preview from the previous release still work until its 15-minute expiry.
        Some(Discussion {
            current: Some(crypt::decrypt(payload).ok()?),
            ..Default::default()
        })
    })
}

pub(in crate::household) fn purchase_draft(payload: &str) -> Option<Value> {
    let d = discussion(payload)?;
    if d.prompt != Prompt::None || d.revision.starts_with("demo-") {
        return None;
    }
    let Inquiry::Buy {
        name,
        amount,
        reservation: None,
    } = d.current?
    else {
        return None;
    };
    Some(json!({"name":name,"amount":amount}))
}

pub(super) fn timeline_edits(payload: &str, revision: &str) -> Option<(Edit, Option<Edit>)> {
    let d = discussion(payload)?;
    if d.prompt != Prompt::None || d.revision != revision {
        return None;
    }
    let Inquiry::Compare(edit @ (Edit::Holiday { .. } | Edit::Order { .. } | Edit::Replan)) = d.current? else {
        return None;
    };
    let earlier = match (&edit, d.earlier) {
        (Edit::Holiday { rule, .. }, Some(Inquiry::Compare(Edit::Holiday { rule: old, cushion })))
            if old.id == rule.id && old.name == rule.name =>
        {
            Some(Edit::Holiday { rule: old, cushion })
        }
        _ => None,
    };
    Some((edit, earlier))
}

pub(in crate::household) fn retry() -> Answer {
    plain("I couldn’t check that just now. Reply with the price in euros or try again.")
        .row(vec![button("Menu", "menu"), link("Open Huisie", "")])
}

async fn next() -> Result<Answer> {
    let message = calendar::next_message().await?;
    Ok(plain(message["text"].as_str().ok_or_else(unavailable)?)
        .calendar()
        .row(vec![button("This week", "week"), button("Next week", "next_week")]))
}

async fn agenda(scope: &Scope, first: &str, last: &str) -> Answer {
    let (Ok(first), Ok(last)) = (day(first), day(last)) else {
        return which_dates();
    };
    if last < first {
        return which_dates();
    }
    match calendar::agenda(scope, first, last).await {
        Ok(text) => plain(text).calendar(),
        Err(_) => plain("I couldn’t reach the family calendar. Please check again before making plans."),
    }
}

fn buy(amount: i64, name: String) -> Inquiry {
    Inquiry::Buy {
        name,
        amount,
        reservation: None,
    }
}

fn holiday(args: &str) -> Option<Inquiry> {
    let parts: Vec<_> = args.split_whitespace().collect();
    let [total, due, travel @ ..] = parts.as_slice() else {
        return None;
    };
    if !valid_date(due) || !matches!(travel, [] | [_, _]) || !travel.iter().all(|d| valid_date(d)) {
        return None;
    }
    let rule = Rule {
        name: "Holiday".into(),
        status: Stage::Active,
        fixed: true,
        target: Some(intake::parse_euros(total).filter(|v| price(*v))?),
        deadline: Some((*due).into()),
        travel_start: travel.first().map(|s| s.to_string()),
        travel_end: travel.last().map(|s| s.to_string()),
        ..Default::default()
    };
    Some(Inquiry::Compare(Edit::Holiday { rule, cushion: None }))
}

fn plan(state: &Snapshot, mut q: Question, old: Option<Inquiry>) -> Option<Inquiry> {
    if q.name.as_ref().is_some_and(|s| !name_ok(s))
        || q.amount.is_some_and(|v| !price(v))
        || q.deposit.is_some_and(|v| !price(v))
        || q.cushion.is_some_and(|v| !money(v))
    {
        return None;
    }
    // “Can we afford a holiday?” can be labelled afford even when the model extracted travel dates.
    if q.ask == Ask::Afford
        && (q.travel_start.is_some() || q.travel_end.is_some() || q.name.as_deref().is_some_and(intake::trip_label))
    {
        q.ask = Ask::Holiday;
    }
    if q.ask == Ask::FollowUp {
        return chat::continued(old?, &q);
    }
    let existing = q
        .name
        .as_ref()
        .and_then(|name| state.cards.iter().find(|c| c.rule.name.eq_ignore_ascii_case(name)));
    match q.ask {
        Ask::Afford if q.deadline.is_none() && q.deposit.is_none() && q.deposit_by.is_none() && q.cushion.is_none() => {
            Some(buy(q.amount?, q.name.unwrap_or_else(|| "Purchase".into())))
        }
        Ask::Replan => Some(Inquiry::Compare(Edit::Replan)),
        Ask::Order => Some(Inquiry::Compare(chat::reorder(
            state,
            existing?,
            q.position,
            q.before.as_deref(),
        )?)),
        Ask::Holiday => {
            if q.name.is_none()
                && let Some(previous) = old
                && let Some(changed) = chat::continued(previous, &q)
            {
                return Some(changed);
            }
            let rule = match existing {
                Some(c) if c.rule.monthly > 0 || c.rule.minimum > 0 => return None,
                Some(c) => c.rule.clone(),
                None => Rule {
                    name: q.name.clone().unwrap_or_else(|| "Holiday".into()),
                    ..Default::default()
                },
            };
            Some(chat::update_trip(rule, &q, None))
        }
        _ => None,
    }
}

fn trip(inquiry: &Inquiry) -> Option<&Rule> {
    match inquiry {
        Inquiry::Trip { rule, .. } | Inquiry::Compare(Edit::Holiday { rule, .. }) => Some(rule),
        _ => None,
    }
}

impl Discussion {
    fn resolve_trip(&mut self, q: &mut Question, checks: &intake::Checks, continuing: bool) {
        if let Some(active) = self.current.as_ref().and_then(trip) {
            let same = q
                .name
                .as_deref()
                .is_none_or(|name| intake::trip_label(name) || name.eq_ignore_ascii_case(&active.name));
            if checks.separate_trip || (q.ask == Ask::FollowUp && !same) {
                q.ask = Ask::Holiday;
                *self = Self::default();
                return;
            }
            // The classifier can return a fresh holiday or purchase for a change to "the trip".
            if same
                && (q.ask == Ask::Holiday || q.ask == Ask::Afford && (continuing || q.name.is_some()))
                && (q.amount.is_some() || checks.uncertain.contains(&Field::Amount))
                && q.deadline.is_none()
                && q.deposit.is_none()
                && q.deposit_by.is_none()
                && q.travel_start.is_none()
                && q.travel_end.is_none()
            {
                q.ask = Ask::FollowUp;
                return;
            }
        }
        if !continuing {
            *self = Self::default();
        }
    }

    fn replace(&mut self, next: Inquiry) {
        if let Some(old @ Inquiry::Compare(Edit::Holiday { rule, cushion })) = &self.current
            && let Some(changed) = trip(&next)
            && rule.name == changed.name
            && rule.travel_start.is_some() == rule.travel_end.is_some()
        {
            if matches!(&next,Inquiry::Compare(Edit::Holiday{rule:r,cushion:c}) if r==rule && c==cushion) {
                return;
            }
            self.earlier = Some(old.clone());
            self.earlier_saved = self.saved.is_some();
        } else if trip(&next).is_none()
            || self.earlier.as_ref().and_then(trip).map(|r| &r.name) != trip(&next).map(|r| &r.name)
        {
            self.earlier = None;
        }
        self.current = Some(next);
        self.saved = None;
    }

    fn amount(&self, value: i64) -> Option<Inquiry> {
        match (&self.prompt, &self.current) {
            (Prompt::Purchase(name), _) => Some(buy(value, name.clone())),
            (Prompt::Deposit, Some(Inquiry::Trip { rule, cushion })) => {
                let mut rule = rule.clone();
                rule.deposit = Some(value);
                Some(chat::trip(rule, *cushion))
            }
            (_, Some(old)) => chat::price_change(old.clone(), value),
            _ => None,
        }
    }

    fn date(&self, day: &str) -> Option<Inquiry> {
        let old = self.current.as_ref()?;
        let mut rule = trip(old)?.clone();
        match self.prompt {
            Prompt::Deadline => rule.deadline = Some(day.into()),
            Prompt::DepositBy => rule.deposit_by = Some(day.into()),
            Prompt::Start => rule.travel_start = Some(day.into()),
            Prompt::End => rule.travel_end = Some(day.into()),
            _ => return None,
        }
        let cushion = match old {
            Inquiry::Trip { cushion, .. } | Inquiry::Compare(Edit::Holiday { cushion, .. }) => *cushion,
            _ => return None,
        };
        Some(chat::trip(rule, cushion))
    }
}

async fn save_idea(scope: Scope, id: i64, entry: Entry) -> Result<Answer> {
    let Entry::Idea { name, .. } = &entry else {
        return Ok(plain(BOARD));
    };
    if !name_ok(name) {
        return prompt("idea");
    }
    let text = format!("Added {name} to Ideas. No money allocated.");
    let request = format!("telegram-idea-{id:016}");
    let result = board::write(scope, &request, "", board::Write::Save { entry }).await?;
    if let Some(error) = result["error"].as_str() {
        return Ok(plain(error));
    }
    Ok(plain(text).row(vec![link("Open idea", &format!("#goal-{}", result["saved"]))]))
}

async fn save(scope: Scope, message: i64, mut d: Discussion) -> Result<Answer> {
    let Some(current) = d.current.take() else {
        return Ok(menu());
    };
    let edit = match current {
        Inquiry::Fact(entry @ Entry::Idea { .. }) => return save_idea(scope, message, entry).await,
        Inquiry::Buy { name, amount, .. } => {
            return save_idea(
                scope,
                message,
                Entry::Idea {
                    name,
                    task: Some(format!("Check the price of {}", euros(amount))),
                    trip: None,
                },
            )
            .await;
        }
        Inquiry::Compare(edit @ Edit::Holiday { .. }) => edit,
        _ => return Ok(plain(BOARD)),
    };
    let mut options = vec![];
    if !d.earlier_saved
        && let Some(Inquiry::Compare(first @ Edit::Holiday { .. })) = d.earlier.take()
    {
        options.push(first);
    }
    options.push(edit);
    let result = board::save_options(scope, message, &d.revision, &options).await?;
    if let Some(error) = result["error"].as_str() {
        return Ok(plain(error).row(vec![button("Things to decide", "decide")]));
    }
    let id = result["saved"].as_i64().ok_or_else(unavailable)?;
    let names = scope.names().await?;
    let partner = names.actor(3 - scope.actor_id, home::PARTNERS);
    let what = if options.len() == 2 {
        "Both options"
    } else {
        "The option"
    };
    let saved = resume(scope, id).await?.ok_or_else(unavailable)?;
    plain(format!("{what} saved. {partner}, you can resume here or review the latest option together on the board.\nNothing funded. Both approvals are still needed."))
        .row(vec![button("Resume comparison",&format!("resume{id}")),link("Review together",&format!("#option-{id}"))])
        .row(vec![link("Open goal",&format!("#goal-{}",result["goal"]))])
        .remember(saved)
}

async fn resume(scope: Scope, id: i64) -> Result<Option<Discussion>> {
    let rows = db::query!(
        "SELECT proposed FROM plan_options WHERE chat_id={scope.chat_id} AND id<={id}
        AND goal_id=(SELECT goal_id FROM plan_options WHERE id={id} AND chat_id={scope.chat_id} AND json_extract(proposed,'$.kind')='holiday')
        AND json_extract(proposed,'$.kind')='holiday' ORDER BY id DESC LIMIT 2"
    )
    .select()
    .await?;
    let mut choices = vec![];
    for row in rows {
        let edit: Edit = serde_json::from_str(&row.try_get::<String>("proposed")?)?;
        choices.push(Inquiry::Compare(edit));
    }
    let mut options = choices.into_iter();
    Ok(options.next().map(|current| Discussion {
        current: Some(current),
        earlier: options.next(),
        saved: Some(id),
        ..Default::default()
    }))
}

async fn callback(scope: Scope, id: i64, message: i64, data: &str, old: Option<Discussion>) -> Result<Answer> {
    let action = data.strip_prefix("h:").unwrap_or("");
    match action {
        "menu" => return Ok(menu()),
        "check" | "idea" | "trip" => return prompt(action),
        "calendar" => return next().await,
        "week" | "next_week" => {
            let (start, end) = calendar::week(amsterdam_now()?.date(), action == "next_week")?;
            return Ok(agenda(&scope, &start.to_string(), &end.to_string()).await);
        }
        "decide" => return decisions(&scope).await,
        "goals" | "finances" => return overview(&scope, &ledger::read(&scope).await?, action == "finances").await,
        _ => (),
    }
    let stale = || plain(EXPIRED).row(vec![button("Things to decide", "decide"), button("Menu", "menu")]);
    let mut d = if let Some(option) = action.strip_prefix("resume").and_then(|v| v.parse::<i64>().ok()) {
        let Some(saved) = resume(scope, option).await? else {
            return Ok(stale());
        };
        saved
    } else {
        let Some(d) = old.filter(|d| d.actions.iter().any(|a| a == data)) else {
            return Ok(stale());
        };
        d
    };
    match action {
        "save" => return save(scope, message, d).await,
        "as_buy" | "as_trip" => {
            let Some(amount) = d.choices.first().copied() else {
                return Ok(stale());
            };
            d.replace(if action == "as_buy" {
                buy(amount, "Purchase".into())
            } else {
                chat::trip(
                    Rule {
                        name: "Holiday".into(),
                        status: Stage::Active,
                        fixed: true,
                        target: Some(amount),
                        ..Default::default()
                    },
                    None,
                )
            });
        }
        "start_date" => {
            return clarify(
                d,
                Prompt::Start,
                "When does the trip start? Reply with YYYY-MM-DD.",
                vec![],
            );
        }
        "price" => {
            return clarify(
                d,
                Prompt::Total,
                "What price should I try instead? Reply in euros.",
                vec![],
            );
        }
        "amount0" | "amount1" => {
            let index = usize::from(action == "amount1");
            let Some(changed) = d.choices.get(index).and_then(|v| d.amount(*v)) else {
                return Ok(stale());
            };
            d.replace(changed);
        }
        "dates" => {
            let Some((from, to)) = d.alternative.take() else {
                return Ok(stale());
            };
            let Some(Inquiry::Compare(Edit::Holiday { mut rule, cushion })) = d.current.clone() else {
                return Ok(stale());
            };
            rule.travel_start = Some(from);
            rule.travel_end = Some(to);
            d.replace(chat::trip(rule, cushion));
        }
        _ => (),
    }
    let l = ledger::read(&scope).await?;
    render(&scope, &l, id, d, action).await
}

fn focus(d: &Discussion) -> &'static str {
    match d.prompt {
        Prompt::Deadline => "The partner is answering when a holiday’s final payment is due. Use follow_up.deadline.",
        Prompt::DepositBy => "The partner is giving the deposit due date. Use follow_up.deposit_by.",
        Prompt::Start => "The partner is giving the first travel date. Use follow_up.travel_start.",
        Prompt::End => "The partner is giving the last travel date. Use follow_up.travel_end.",
        Prompt::Deposit => "The partner is giving the required deposit in euros. Use follow_up.deposit.",
        Prompt::Idea => "The partner is naming an unfunded idea. Use goal.",
        Prompt::Purchase(_) => "The partner is checking a purchase price. Use afford.",
        _ if d.current.as_ref().and_then(trip).is_some() => {
            "There is an active trip. A new total for it, even a price alone or asking its effect on savings, \
             is follow_up with only the stated changes. Leave name null for 'the trip'. A destination and a price \
             mean holiday with that place as name, even without the word trip. Use afford for a different purchase."
        }
        _ if matches!(d.current, Some(Inquiry::Buy { .. })) => {
            "We are checking a purchase price. Use follow_up for a price change."
        }
        _ => "",
    }
}

fn next_week(q: &mut Question, d: &Discussion) -> Option<()> {
    let old = trip(d.current.as_ref()?)?;
    let later = |date: &Option<String>| {
        day(date.as_ref()?)
            .ok()?
            .checked_add(7.days())
            .ok()
            .map(|d| d.to_string())
    };
    q.ask = Ask::FollowUp;
    q.travel_start = Some(later(&old.travel_start)?);
    q.travel_end = Some(later(&old.travel_end)?);
    Some(())
}

pub(crate) async fn answer(
    scope: Scope,
    id: i64,
    input: Input,
    previous: Option<String>,
    saved: Option<i64>,
) -> Result<Answer> {
    if !home::agent() || !scope.is_current().await? {
        return Err(unavailable());
    }
    let old = match (previous.as_deref().and_then(discussion), saved) {
        (None, Some(saved)) => resume(scope, saved).await?,
        (context, _) => context,
    };
    if let Input::Callback { message_id, data, .. } = input {
        return Box::pin(callback(scope, id, message_id, &data, old)).await;
    }
    let mut d = old.unwrap_or_default();
    let mut trial = None;
    let input = match input {
        Input::Command { text, reply_to } => {
            let (cmd, args) = text.split_once(char::is_whitespace).unwrap_or((&text, ""));
            let args = args.trim();
            match cmd {
                "/start" | "/help" => return Ok(menu()),
                "/calendar" | "/next" => return next().await,
                "/decide" => return decisions(&scope).await,
                "/goals" | "/finances" => {
                    return overview(&scope, &ledger::read(&scope).await?, cmd == "/finances").await;
                }
                "/idea" => {
                    return save_idea(
                        scope,
                        id,
                        Entry::Idea {
                            name: args.into(),
                            task: None,
                            trip: None,
                        },
                    )
                    .await;
                }
                "/dates" => {
                    let days: Vec<_> = args.split_whitespace().collect();
                    return Ok(match days.as_slice() {
                        [day] => agenda(&scope, day, day).await,
                        [first, last] => agenda(&scope, first, last).await,
                        _ => plain("Use /dates followed by one or two YYYY-MM-DD dates."),
                    });
                }
                "/afford" => {
                    let Some(v) = intake::parse_euros(args).filter(|v| price(*v)) else {
                        return prompt("check");
                    };
                    trial = Some(buy(v, "Purchase".into()));
                }
                "/holiday" => {
                    trial = holiday(args);
                    if trial.is_none() {
                        return prompt("trip");
                    }
                }
                "/ask" if !args.is_empty() => (),
                _ => return Ok(menu()),
            }
            Input::Text {
                text: args.into(),
                reply_to: reply_to.unwrap_or_default(),
            }
        }
        other => other,
    };
    if trial.is_none()
        && let Input::Text { text, .. } = &input
    {
        if d.prompt == Prompt::Idea {
            return idea(text.clone(), None).await;
        }
        if let Some(value) = intake::parse_euros(text).filter(|v| price(*v)) {
            trial = d.amount(value);
            if trial.is_none() {
                return plain(format!("Should I check {} as a purchase or as a trip?", euros(value)))
                    .row(vec![
                        button("Check purchase", "as_buy"),
                        button("Plan a trip", "as_trip"),
                    ])
                    .remember(Discussion {
                        choices: vec![value],
                        ..Default::default()
                    });
            }
        } else if valid_date(text) {
            trial = d.date(text);
        }
    }
    if let Some(inquiry) = trial {
        d.replace(inquiry);
        return render(&scope, &ledger::read(&scope).await?, id, d, "").await;
    }
    interpret(scope, id, input, d).await
}

pub(in crate::household) async fn participate(
    scope: Scope,
    id: i64,
    messages: Vec<(i64, Input)>,
    previous: Option<String>,
    recent: bool,
) -> Result<Option<Answer>> {
    if !home::agent() || !scope.is_current().await? {
        return Ok(None);
    }
    let mut evidence = Vec::with_capacity(messages.len());
    for (actor, input) in messages {
        evidence.push((actor, intake::read(input).await?));
    }
    conversation(scope, id, evidence, previous, recent).await
}

pub(crate) async fn web(scope: Scope, id: i64, evidence: intake::Evidence, previous: Option<String>) -> Result<Answer> {
    let text = &evidence.0;
    if evidence.1.is_none() && evidence.2.is_none() {
        let command = text.starts_with('/');
        if command
            || intake::parse_euros(text).is_some()
            || valid_date(text)
            || previous
                .as_deref()
                .and_then(discussion)
                .is_some_and(|d| d.prompt == Prompt::Idea)
        {
            let input = if command {
                Input::Command {
                    text: evidence.0,
                    reply_to: None,
                }
            } else {
                Input::Text {
                    text: evidence.0,
                    reply_to: 0,
                }
            };
            return Box::pin(answer(scope, id, input, previous, None)).await;
        }
    }
    let voice = evidence.1.is_some();
    let photo = evidence.2.is_some();
    let reply = Box::pin(conversation(
        scope,
        id,
        vec![(scope.actor_id, evidence)],
        previous,
        false,
    ))
    .await?;
    Ok(reply.unwrap_or_else(|| {
        plain(if photo {
            "I couldn’t pick out a single price. What total in euros should I check?"
        } else if voice {
            "I got your voice note, but I’m not sure what to check. Could you say the date, amount or goal you have in mind?"
        } else {
            "I’m not sure what you mean yet. What date, amount or goal should we look at?"
        })
    }))
}

async fn conversation(
    scope: Scope,
    id: i64,
    messages: Vec<(i64, intake::Evidence)>,
    previous: Option<String>,
    recent: bool,
) -> Result<Option<Answer>> {
    use intake::conversation::Help;
    let voice = matches!(messages.as_slice(), [(_, (_, Some(_), _))]);
    let d = previous.as_deref().and_then(discussion).unwrap_or_default();
    let Some(reading) = intake::conversation::listen(messages, focus(&d), recent).await? else {
        return Ok(None);
    };
    let response = match reading.request {
        Help::SpendingRoom {} => overview(&scope, &ledger::read(&scope).await?, true).await?,
        Help::NextEvent {} => next().await?,
        Help::Dates { first, last, .. } => agenda(&scope, &first, last.as_ref().unwrap_or(&first)).await,
        Help::Chat { topic } => chat_reply(topic, voice),
        Help::Idea { name } if name_ok(&name) => idea(name, None).await?,
        Help::Idea { .. } => return Ok(None),
        Help::Plan { question, checks } => {
            let view = if reading.photo { "photo" } else { "" };
            respond(
                scope,
                id,
                Intent::Plan { question, checks },
                d,
                view,
                reading.continuing,
            )
            .await?
        }
    };
    Ok((!matches!(response.text.as_str(), BOARD | CLARIFY)).then_some(response))
}

async fn interpret(scope: Scope, id: i64, input: Input, d: Discussion) -> Result<Answer> {
    let view = if matches!(input, Input::Photo { .. }) {
        "photo"
    } else {
        ""
    };
    let intent = {
        let today = amsterdam_now()?.date().to_string();
        let mut list = match Box::pin(intake::extract_requests(input, &today, false, focus(&d))).await {
            Ok(list) => list,
            Err(_) if view == "photo" => {
                return clarify(
                    d,
                    Prompt::Total,
                    "I couldn’t read that quote. What is the full total in euros?",
                    vec![],
                );
            }
            Err(_) => return retry().remember(d),
        };
        if list.len() != 1 {
            return plain(CLARIFY).row(vec![button("Menu", "menu")]).remember(d);
        }
        list.pop().ok_or_else(unavailable)?
    };
    respond(scope, id, intent, d, view, true).await
}

async fn respond(
    scope: Scope,
    id: i64,
    intent: Intent,
    mut d: Discussion,
    view: &str,
    continuing: bool,
) -> Result<Answer> {
    let l = ledger::read(&scope).await?;
    let state = &l.state;
    let inquiry = match intent {
        Intent::NextEvent { .. } => return next().await,
        Intent::Plan {
            question: Question { ask: Ask::Summary, .. },
            ..
        } => return overview(&scope, &l, false).await,
        Intent::Plan { mut question, checks } => {
            if view != "photo" {
                d.resolve_trip(&mut question, &checks, continuing);
            } else if !continuing {
                d = Discussion::default();
            }
            if (l.demo || super::super::playground::enabled())
                && let Some(title) = &question.name
                && let Some(trip) = state.cards.iter().find(|c| {
                    c.rule.travel_start.is_some()
                        && match question.ask {
                            Ask::Afford => title.eq_ignore_ascii_case(&c.rule.name),
                            Ask::Holiday => title
                                .split_whitespace()
                                .any(|word| word.eq_ignore_ascii_case(&c.rule.name)),
                            _ => false,
                        }
                })
            {
                question.ask = Ask::Holiday;
                question.name = Some(trip.rule.name.clone());
            }
            if matches!(
                question.ask,
                Ask::Bought | Ask::Paid | Ask::Refund | Ask::Reserve | Ask::Skip
            ) {
                return Ok(plain(BOARD));
            }
            let unanchored = checks.next_week && next_week(&mut question, &d).is_none();
            if question.ask == Ask::Afford && question.name.is_none() && d.current.as_ref().and_then(trip).is_some() {
                question.ask = Ask::FollowUp;
            }
            if question.ask == Ask::FollowUp && matches!(d.prompt, Prompt::Purchase(_)) {
                question.ask = Ask::Afford;
            }
            let uncertain = checks.uncertain.contains(&Field::Amount);
            let dates = unanchored || checks.uncertain.contains(&Field::Date);
            let travel = unanchored
                || question.travel_start.is_some()
                || question.travel_end.is_some()
                || d.current
                    .as_ref()
                    .and_then(trip)
                    .is_some_and(|r| r.travel_start.is_some());
            let holiday = matches!(question.ask, Ask::Holiday)
                || question.travel_start.is_some()
                || question.travel_end.is_some()
                || matches!(question.ask, Ask::FollowUp) && d.current.as_ref().and_then(trip).is_some();
            if uncertain {
                question.amount = None;
                question.deposit = None;
                question.cushion = None;
            }
            if dates {
                question.travel_start = None;
                question.travel_end = None;
                question.deadline = None;
                question.deposit_by = None;
            }
            if uncertain || (question.amount.is_none() && question.ask == Ask::Afford && !holiday) {
                let name = question
                    .name
                    .clone()
                    .filter(|s| name_ok(s))
                    .unwrap_or_else(|| "Purchase".into());
                let waiting = if holiday || question.ask == Ask::FollowUp && d.current.is_some() {
                    if holiday
                        && let Some(
                            Inquiry::Compare(Edit::Holiday { mut rule, cushion }) | Inquiry::Trip { mut rule, cushion },
                        ) = plan(state, question, d.current.clone())
                    {
                        // An unconfirmed price must not turn a tentative change of dates into option A.
                        rule.target = None;
                        d.replace(Inquiry::Trip { rule, cushion });
                    }
                    Prompt::Total
                } else {
                    Prompt::Purchase(name)
                };
                return clarify(
                    d,
                    waiting,
                    if checks.choices.is_empty() {
                        "What’s the full price in euros? Reply with the exact amount."
                    } else {
                        "Which total should I check? Tap a price or reply with the exact amount in euros."
                    },
                    checks.choices,
                );
            }
            if dates {
                if let Some(
                    Inquiry::Compare(Edit::Holiday { mut rule, cushion }) | Inquiry::Trip { mut rule, cushion },
                ) = plan(state, question, d.current.clone())
                {
                    if travel {
                        rule.travel_start = None;
                        rule.travel_end = None;
                    } else {
                        rule.deadline = None;
                    }
                    d.replace(Inquiry::Trip { rule, cushion });
                }
                if travel {
                    return clarify(
                        d,
                        Prompt::Start,
                        "Which date should the trip start? Reply with YYYY-MM-DD.",
                        vec![],
                    );
                }
                return clarify(
                    d,
                    Prompt::Deadline,
                    "When is the final payment due? Reply with YYYY-MM-DD.",
                    vec![],
                );
            }
            plan(state, question, d.current.clone())
        }
        Intent::Scenario {
            purpose,
            amount: Some(amount),
            checks,
            ..
        } if purpose.is_empty() && price(amount) && checks.uncertain.is_empty() => d.amount(amount),
        Intent::Goal {
            name,
            operation: None,
            amount,
            checks,
            ..
        } if checks.uncertain.is_empty() => return idea(name, amount).await,
        Intent::Budget { category, period, .. }
            if category.as_deref() != Some("groceries") && period.as_deref().is_none_or(|p| p == &state.today[..7]) =>
        {
            return overview(&scope, &l, true).await;
        }
        _ => return Ok(plain(BOARD)),
    };
    let Some(inquiry) = inquiry else {
        return plain(CLARIFY).row(vec![button("Menu", "menu")]).remember(d);
    };
    d.replace(inquiry);
    render(&scope, &l, id, d, view).await
}
