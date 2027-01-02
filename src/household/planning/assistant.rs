//! Group discussions can preview plans. Saving an idea or option requires an explicit action.
mod context;
mod costs;
mod explore;
mod follow;
mod limits;
mod payments;
mod questions;
mod replies;
mod slots;
mod status;
mod timeline;
pub(in crate::household) mod watch;

use super::super::{
    calendar, home,
    intake::{
        self,
        conversation::{BillDetail, Follow, Help, Language, Lookup, Prompt},
    },
    language::say,
    telegram::Input,
};
use super::{
    chat::{Ask, Inquiry, Question},
    *,
};
use follow::*;
use laravel::{Result, crypt};
use replies::*;
use serde_json::{Value, json};

const BOARD: &str = "Open the private board to record or approve changes. Nothing was changed.";
const EXPIRED: &str = "That preview expired. Resume a saved option or start a new question.";
fn clarification(lang: Language) -> &'static str {
    lang.pick(
        "Which purchase, goal or trip should I check?",
        "Welke aankoop, welk doel of welke reis zal ik checken?",
        "Watter aankoop, doelwit of reis moet ek nagaan?",
    )
}

#[derive(Serialize, Deserialize)]
pub(crate) enum Aside {
    Calendar,
    Day(String),
    Search(slots::Search),
    Slot {
        date: String,
        start: String,
        end: Option<String>,
    },
    Bill(String),
    Bills(Vec<String>),
    Extra,
    Retry,
}

pub(crate) struct Answer {
    pub text: String,
    pub chart: Option<Vec<u8>>,
    pub buttons: Vec<Vec<Value>>,
    pub context: Option<String>,
    pub ask: bool,
    pub aside: Option<Aside>,
    pub dismissed: bool,
    pub language: Language,
    useful_warning: bool,
}

fn plain(text: impl Into<String>) -> Answer {
    Answer {
        text: text.into(),
        chart: None,
        buttons: vec![],
        context: None,
        ask: false,
        aside: None,
        dismissed: false,
        language: Language::English,
        useful_warning: false,
    }
}

fn button(label: &str, action: &str) -> Value {
    json!({"text":label,"callback_data":format!("h:{action}")})
}

pub(in crate::household) fn link(label: &str, target: &str) -> Value {
    json!({"text":label,"url":format!("{}{target}",laravel::url::to("/plan"))})
}

impl Answer {
    fn limit_text(&mut self) {
        if self.text.encode_utf16().count() > 3900 {
            self.text = format!(
                "{}…\n{}",
                self.text.chars().take(1850).collect::<String>(),
                self.language.pick(
                    "Open the board for details.",
                    "Bekijk de details op het bord.",
                    "Sien die besonderhede op die bord."
                )
            );
        }
    }

    pub(crate) fn topic(&self) -> Result<Option<String>> {
        self.aside.as_ref().map(crypt::encrypt).transpose()
    }

    pub(crate) fn is_calendar(&self) -> bool {
        matches!(
            self.aside,
            Some(Aside::Calendar | Aside::Day(_) | Aside::Search(_) | Aside::Slot { .. })
        )
    }

    fn calendar(mut self) -> Self {
        self.aside = Some(Aside::Calendar);
        self
    }

    fn row(mut self, row: Vec<Value>) -> Self {
        if !row.is_empty() {
            self.buttons.push(row);
        }
        self
    }

    async fn add_lookups(&mut self, scope: &Scope, also: &[Lookup], lang: Language) -> Result<Vec<Lookup>> {
        let mut answered = Vec::new();
        for &other in also {
            if self.dismissed || answered.contains(&other) {
                continue;
            }
            answered.push(other);
            let extra = lookup(scope, other, None, lang).await?;
            if self.aside.is_none() {
                self.aside = extra.aside;
            }
            if !self.text.is_empty() {
                self.text.push_str("\n\n");
            }
            self.text.push_str(&extra.text);
            if !self.ask {
                for row in extra.buttons {
                    if !self.buttons.contains(&row) {
                        self.buttons.push(row);
                    }
                }
            }
        }

        Ok(answered)
    }

    fn remember(mut self, mut discussion: Discussion) -> Result<Self> {
        self.language = discussion.language;
        self.ask = !matches!(discussion.prompt, Prompt::None | Prompt::Destination) && discussion.choices.is_empty();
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

use costs::{Basket, together};

#[derive(Default, Serialize, Deserialize)]
struct Discussion {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    previews: Vec<context::Preview>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    follow_up_lookups: Vec<Lookup>,
    #[serde(default)]
    language: Language,
    #[serde(default)]
    reference: i64,
    #[serde(default)]
    paused: Option<i64>,
    #[serde(default)]
    slot: Option<watch::Slot>,
    #[serde(default)]
    other: Option<(String, i64)>,
    #[serde(default)]
    pending_edit: Option<(Question, bool)>,
    #[serde(default, alias = "pair", deserialize_with = "costs::read_basket")]
    basket: Option<Basket>,
    #[serde(default)]
    speaker: i64,
    #[serde(default)]
    projection: Option<payments::Projection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limits: Option<limits::Plan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wait: Option<status::Pause>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    explore: Option<explore::Ideas>,
    #[serde(default)]
    quoted: Option<status::Quote>,
    current: Option<Inquiry>,
    earlier: Option<Inquiry>,
    earlier_saved: bool,
    #[serde(default)]
    selected_earlier: bool,
    #[serde(default)]
    earlier_id: Option<i64>,
    prompt: Prompt,
    #[serde(default)]
    pending: Vec<Prompt>,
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

fn unavailable_calendar(lang: Language) -> Answer {
    plain(lang.pick(
        "I couldn’t reach the family calendar. Please check again before making plans.",
        "Ik kon de gezinsagenda niet openen. Controleer de datums nog eens voordat je iets afspreekt.",
        "Ek kon nie die gesinskalender oopmaak nie. Kyk weer voordat julle planne maak.",
    ))
    .calendar()
}

async fn next(lang: Language) -> Answer {
    let Ok(message) = calendar::next_in(lang).await else {
        return unavailable_calendar(lang);
    };
    let Some(text) = message["text"].as_str() else {
        return unavailable_calendar(lang);
    };
    plain(text).calendar().row(week_buttons(lang))
}

async fn agenda(scope: &Scope, first: &str, last: &str, lang: Language) -> Answer {
    let (Ok(first), Ok(last)) = (day(first), day(last)) else {
        return which_dates(lang);
    };
    if last < first {
        return which_dates(lang);
    }
    match calendar::agenda(scope, first, last, lang).await {
        Ok(text) if first == last => {
            let mut answer = plain(text);
            answer.aside = Some(Aside::Day(first.to_string()));
            answer
        }
        Ok(text) => plain(text).calendar(),
        Err(_) => unavailable_calendar(lang),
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

fn purchase_only(q: &Question) -> bool {
    q.deposit.is_none()
        && q.deposit_by.is_none()
        && q.deadline.is_none()
        && q.cushion.is_none()
        && q.travel_start.is_none()
        && q.travel_end.is_none()
}

fn plan(state: &Snapshot, q: Question, old: Option<Inquiry>) -> Option<Inquiry> {
    if q.name.as_ref().is_some_and(|s| !name_ok(s))
        || q.amount.is_some_and(|v| !price(v))
        || q.deposit.is_some_and(|v| !price(v))
        || q.cushion.is_some_and(|v| !money(v))
    {
        return None;
    }
    if q.ask == Ask::FollowUp {
        return chat::continued(old?, &q);
    }
    let existing = q
        .name
        .as_ref()
        .and_then(|name| state.cards.iter().find(|c| c.rule.name.eq_ignore_ascii_case(name)));
    match q.ask {
        Ask::Afford if purchase_only(&q) => Some(buy(q.amount?, q.name.unwrap_or_else(|| "Purchase".into()))),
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
    fn reset(&mut self) {
        *self = Self {
            language: self.language,
            ..Default::default()
        };
    }

    fn named_trip(&self) -> Option<(String, i64)> {
        let rule = trip(self.current.as_ref()?)?;
        (self.reference > 0 && !intake::trip_label(&rule.name)).then(|| (rule.name.clone(), self.reference))
    }

    async fn other_trip(&self) -> Result<Option<Self>> {
        let Some((name, reference)) = &self.other else {
            return Ok(None);
        };
        let payload = super::super::alerts::preview_context(&reference.to_string()).await?;
        let Some(mut other) = payload
            .as_deref()
            .and_then(discussion)
            .filter(|d| d.named_trip().is_some_and(|(found, _)| found == *name))
        else {
            return Ok(None);
        };
        other.other = self.named_trip();
        other.language = self.language;
        Ok(Some(other))
    }

    async fn choose_trip(mut self, scope: Scope, id: i64, other: bool) -> Result<Answer> {
        let Some((question, next_week)) = self.pending_edit.take() else {
            return Ok(plain(EXPIRED));
        };
        if other {
            let Some(chosen) = self.other_trip().await? else {
                return Ok(plain(EXPIRED));
            };
            self = chosen;
        }
        self.other = None;
        self.prompt = Prompt::None;
        let checks = intake::Checks {
            next_week,
            ..Default::default()
        };
        respond(scope, id, question, checks, self, "", true).await
    }

    fn resolve_trip(&mut self, q: &mut Question, checks: &intake::Checks, continuing: bool) {
        if let Some(active) = self.current.as_ref().and_then(trip) {
            let same = q
                .name
                .as_deref()
                .is_none_or(|name| intake::trip_label(name) || name.eq_ignore_ascii_case(&active.name));
            if checks.separate_trip || (q.ask == Ask::FollowUp && !same) {
                q.ask = Ask::Holiday;
                self.reset();
                return;
            }
            // A named correction can be classified as a new holiday, even when only one term changed.
            if same
                && (q.ask == Ask::Holiday || q.ask == Ask::Afford && (continuing || q.name.is_some()))
                && (continuing
                    || q.amount.is_some()
                    || !checks.missing.is_empty()
                    || q.deposit.is_some()
                    || q.deposit_by.is_some()
                    || q.deadline.is_some()
                    || q.travel_start.is_some()
                    || q.travel_end.is_some()
                    || q.cushion.is_some())
            {
                q.ask = Ask::FollowUp;
                return;
            }
        }
        if let Some(Inquiry::Buy { name, .. }) = &self.current {
            if q.name.as_ref().is_some_and(|item| !item.eq_ignore_ascii_case(name)) {
                if q.ask == Ask::FollowUp {
                    q.ask = Ask::Afford;
                }
                self.reset();
                return;
            }
            if q.ask == Ask::Afford && (continuing || q.name.is_some()) {
                q.ask = Ask::FollowUp;
                return;
            }
        }
        if !continuing {
            self.reset();
        }
    }

    fn switch_options(&mut self) {
        std::mem::swap(&mut self.current, &mut self.earlier);
        std::mem::swap(&mut self.saved, &mut self.earlier_id);
        self.earlier_saved = self.earlier_id.is_some();
        self.selected_earlier = !self.selected_earlier;
    }

    fn replace(&mut self, next: Inquiry) {
        self.limits = None;
        self.wait = None;
        self.explore = None;
        self.basket = None;
        self.projection = None;
        self.quoted = None;
        if trip(&next).is_none() {
            self.other = None;
            self.pending_edit = None;
            self.pending.clear();
        }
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
            self.earlier_id = self.saved;
        } else if let (
            Some(old @ Inquiry::Buy { name, amount, .. }),
            Inquiry::Buy {
                name: new,
                amount: changed,
                ..
            },
        ) = (&self.current, &next)
            && name == new
            && amount != changed
        {
            self.earlier = Some(old.clone());
            self.earlier_id = None;
            self.earlier_saved = false;
        } else if trip(&next).is_none()
            || self.earlier.as_ref().and_then(trip).map(|r| &r.name) != trip(&next).map(|r| &r.name)
        {
            self.earlier = None;
            self.earlier_id = None;
            self.earlier_saved = false;
        }
        self.selected_earlier = false;
        self.current = Some(next);
        self.saved = None;
    }

    fn amount(&self, value: i64) -> Option<Inquiry> {
        match (&self.prompt, &self.current) {
            (Prompt::Purchase(name), _) => Some(buy(value, name.clone())),
            (Prompt::Cushion, Some(Inquiry::Trip { rule, .. } | Inquiry::Compare(Edit::Holiday { rule, .. }))) => {
                Some(chat::trip(rule.clone(), Some(value)))
            }
            (
                Prompt::Deposit,
                Some(Inquiry::Trip { rule, cushion } | Inquiry::Compare(Edit::Holiday { rule, cushion })),
            ) => {
                let mut rule = rule.clone();
                rule.deposit = Some(value);
                Some(chat::trip(rule, *cushion))
            }
            (_, Some(old)) => chat::price_change(old.clone(), value),
            _ => None,
        }
    }

    fn try_dates(&mut self) -> Option<()> {
        let (from, to) = self.alternative.take()?;
        let Inquiry::Compare(Edit::Holiday { mut rule, cushion }) = self.current.clone()? else {
            return None;
        };
        rule.travel_start = Some(from);
        rule.travel_end = Some(to);
        self.replace(chat::trip(rule, cushion));
        Some(())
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

async fn save_idea(scope: Scope, id: i64, entry: Entry, lang: Language, source: Option<Discussion>) -> Result<Answer> {
    let Entry::Idea { name, .. } = &entry else {
        return Ok(plain(BOARD));
    };
    if !name_ok(name) {
        return prompt("idea", lang);
    }
    let text = say!(
        lang,
        "Added {name} to Ideas. No money allocated.",
        "{name} is als idee bewaard. Geen geld gereserveerd.",
        "{name} is as ’n idee gestoor. Geen geld toegewys nie."
    );
    let request = format!("telegram-idea-{id:016}");
    let revision = source.as_ref().map_or("", |d| d.revision.as_str());
    let result = board::write(scope, &request, revision, board::Write::Save { entry }).await?;
    if let Some(error) = result["error"].as_str() {
        return Ok(plain(error));
    }
    let goal = result["saved"].as_i64().ok_or_else(unavailable)?;
    let answer = plain(text).row(vec![link(
        lang.pick("Open idea", "Bekijk idee", "Sien idee"),
        &format!("#goal-{goal}"),
    )]);
    if let Some(mut d) = source {
        d.saved = Some(goal);
        return watch::offer(scope, d, answer).await;
    }
    Ok(answer)
}

async fn save(scope: Scope, message: i64, mut d: Discussion) -> Result<Answer> {
    let lang = d.language;
    let Some(current) = d.current.clone() else {
        return Ok(menu(lang));
    };
    let edit = match current {
        Inquiry::Fact(entry @ Entry::Idea { .. }) => return save_idea(scope, message, entry, lang, None).await,
        Inquiry::Buy { name, amount, .. } => {
            return save_idea(
                scope,
                message,
                Entry::Idea {
                    name,
                    task: Some(watch::task(lang, amount)),
                    trip: None,
                    saved_check: d.quoted.as_ref().map(crypt::encrypt).transpose()?,
                },
                lang,
                Some(d),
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
        lang.pick("Both options saved.", "Beide opties bewaard.", "Albei opsies gestoor.")
    } else {
        lang.pick("The option is saved.", "De optie is bewaard.", "Die opsie is gestoor.")
    };
    let mut saved = resume(scope, id).await?.ok_or_else(unavailable)?;
    saved.language = lang;
    plain(say!(lang,"{what} {partner}, you can review the latest option together on the board. Nothing funded. Both approvals are still needed.",
        "{what} {partner}, bekijk de laatste optie samen op het bord. Er is niets gereserveerd. Jullie moeten nog allebei goedkeuren.",
        "{what} {partner}, kyk saam na die jongste opsie op die bord. Geen geld is toegewys nie. Julle moet albei nog goedkeur."))
        .row(vec![button(lang.pick("Resume comparison","Verder vergelijken","Vergelyk verder"),&format!("resume{id}")),link(lang.pick("Review together","Samen bekijken","Kyk saam"),&format!("#option-{id}"))])
        .row(vec![link(lang.pick("Open goal","Doel bekijken","Sien doelwit"),&format!("#goal-{}",result["goal"]))])
        .remember(saved)
}

async fn resume(scope: Scope, id: i64) -> Result<Option<Discussion>> {
    let rows = db::query!(
        "SELECT id,proposed FROM plan_options WHERE chat_id={scope.chat_id} AND id<={id}
        AND goal_id=(SELECT goal_id FROM plan_options WHERE id={id} AND chat_id={scope.chat_id} AND json_extract(proposed,'$.kind')='holiday')
        AND json_extract(proposed,'$.kind')='holiday' ORDER BY id DESC LIMIT 2"
    )
    .select()
    .await?;
    let mut choices = vec![];
    for row in rows {
        let edit: Edit = serde_json::from_str(&row.try_get::<String>("proposed")?)?;
        choices.push((row.try_get::<i64>("id")?, Inquiry::Compare(edit)));
    }
    let mut options = choices.into_iter();
    Ok(options.next().map(|(_, current)| {
        let (earlier_id, earlier) = options.next().unzip();
        Discussion {
            current: Some(current),
            earlier,
            earlier_id,
            earlier_saved: earlier_id.is_some(),
            saved: Some(id),
            ..Default::default()
        }
    }))
}

async fn callback(scope: Scope, id: i64, message: i64, data: &str, old: Option<Discussion>) -> Result<Answer> {
    let lang = old.as_ref().map(|d| d.language).unwrap_or_default();
    let action = data.strip_prefix("h:").unwrap_or("");
    match action {
        "menu" => {
            return menu(lang).remember(Discussion {
                language: lang,
                ..Default::default()
            });
        }
        "check" | "idea" | "trip" => return prompt(action, lang),
        "calendar" => return Ok(next(lang).await),
        "week" | "next_week" => {
            let (start, end) = calendar::week(amsterdam_now()?.date(), action == "next_week")?;
            return Ok(agenda(&scope, &start.to_string(), &end.to_string(), lang).await);
        }
        "decide" => return decisions(&scope, lang).await,
        "goals" | "finances" => {
            return overview(&scope, &ledger::read(&scope).await?, action == "finances", lang).await;
        }
        _ => (),
    }
    let stale = || plain(EXPIRED).row(vec![button("Things to decide", "decide"), button("Menu", "menu")]);
    if let Some(token) = action.strip_prefix("unwatch:") {
        return Ok(if super::super::alerts::cancel_idea(token).await? {
            plain(lang.pick(
                "Alert off. The idea stays on your board.",
                "Melding uit. Het idee blijft op het bord.",
                "Kennisgewing af. Die idee bly op die bord.",
            ))
        } else {
            stale()
        });
    }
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
    d.language = lang;
    match action {
        "save" => return save(scope, message, d).await,
        "back" => return d.back(scope, id, Follow::Back, None).await,
        "watch" | "recheck" => return watch::act(scope, id, d, action).await,
        "why" if d.basket.is_some() => {
            let pair = d.basket.ok_or_else(unavailable)?;
            return together(&ledger::read(&scope).await?, id, pair, d.language, true);
        }
        "trip0" | "trip1" if d.prompt == Prompt::Destination => {
            return d.choose_trip(scope, id, action == "trip1").await;
        }
        "as_buy" | "as_trip" => {
            if !d.classify_price(action == "as_trip", lang) {
                return Ok(stale());
            }
        }
        "start_date" => {
            return clarify(d, Prompt::Start, ask_for(&Prompt::Start, lang), vec![]);
        }
        "price" => {
            return clarify(d, Prompt::Total, ask_for(&Prompt::Total, lang), vec![]);
        }
        "amount0" | "amount1" => {
            let index = usize::from(action == "amount1");
            let Some(changed) = d.choices.get(index).and_then(|v| d.amount(*v)) else {
                return Ok(stale());
            };
            d.replace(changed);
        }
        "dates" if d.try_dates().is_none() => return Ok(stale()),
        _ => (),
    }
    let l = ledger::read(&scope).await?;
    render(&scope, &l, id, d, action).await
}

fn guidance(d: &Discussion, adding: bool) -> &'static str {
    match d.prompt {
        Prompt::Deadline => "The partner is answering when a holiday’s final payment is due. Use follow_up.deadline.",
        Prompt::DepositBy => "The partner is giving the deposit due date. Use follow_up.deposit_by.",
        Prompt::Start => "The partner is giving the first travel date. Use follow_up.travel_start.",
        Prompt::End => "The partner is giving the last travel date. Use follow_up.travel_end.",
        Prompt::Cushion => "They are clarifying the monthly cushion. Use follow_up.cushion.",
        Prompt::Deposit => "The partner is giving the required deposit in euros. Use follow_up.deposit.",
        Prompt::Idea => "The partner is naming an unfunded idea. Use idea.",
        Prompt::Purchase(_) => "A purchase price is missing. A new trip still uses holiday with the destination name.",
        Prompt::Paid => "The partner is clarifying the amount paid. Use follow_up.amount.",
        Prompt::Total => "The whole price is missing. Use follow_up.amount.",
        Prompt::Destination => "Which trip should the proposed change apply to?",
        _ if d.projection.is_some() => {
            "A what-if is active. For a monthly cost, first debit date or goal contribution use plan.follow_up. Answer questions about this estimate with follow.why. Never assume a transaction."
        }
        _ if let Some(pair) = &d.basket => {
            if pair.each {
                "The price per person and count of two are known. A safe price each is follow.action=per_person_limit."
            } else if !pair.editable() {
                "Use costs for alternatives, inclusion or a missing price. Keep any protected amount separate."
            } else {
                "There is an itemised preview. Use revise for edits. Checking the whole plan again is follow.action=both."
            }
        }
        _ if matches!(d.current, Some(Inquiry::Fact(Entry::Idea { .. }))) => {
            "An unfunded idea is awaiting a tap to save."
        }
        _ if d.current.as_ref().and_then(trip).is_some() && d.earlier.as_ref().and_then(trip).is_some() => {
            "There is an active trip with two alternative quotes. Which one preserves another goal or its timing? \
             Use follow.action=protect_dates to pick one. Only use compare for a side-by-side comparison. \
             For availability or conflicts of the selected option use follow.action=check_clash."
        }
        _ if d.current.as_ref().and_then(trip).is_some() => {
            "There is an active trip. If the price goes up or down use plan.question.ask=follow_up with just the new amount in cents. Leave name null for 'the trip'. \
             A new destination means holiday. A conflict check for this trip is follow.action=check_clash."
        }
        _ if adding && matches!(d.current, Some(Inquiry::Buy { .. })) => {
            "One purchase already has a verified price. To add a purchase use together, first=null, second=the quoted amount span and name=the new item."
        }
        _ if matches!(d.current, Some(Inquiry::Buy { .. })) => {
            "One purchase is priced. Its maximum safe price is follow.action=price_limit. Another item in addition \
             is together. A unit price for two people is for_two. A replacement total is plan with ask=follow_up."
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

#[derive(Default)]
pub(crate) struct Context {
    pub previous: Option<String>,
    pub saved: Option<i64>,
    pub quote: Option<(i64, Input)>,
    pub topic: Option<String>,
    pub explicit: bool,
}

pub(crate) async fn answer(scope: Scope, id: i64, input: Input, context: Context) -> Result<Answer> {
    let Context {
        previous,
        saved,
        quote,
        topic,
        explicit,
    } = context;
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
    if explicit && d.prompt != Prompt::Destination {
        d.other = None;
    }
    if let Some((actor, quoted)) = quote {
        let quoted = intake::read(quoted).await?;
        let latest = intake::read(input).await?;
        return addressed(scope, id, vec![(actor, quoted), (scope.actor_id, latest)], d, None).await;
    }
    let lang = d.language;
    let mut trial = None;
    let input = match input {
        Input::Command { text, reply_to } => {
            let (cmd, args) = text.split_once(char::is_whitespace).unwrap_or((&text, ""));
            let args = args.trim();
            match cmd {
                "/start" => {
                    return menu(lang).remember(Discussion {
                        language: lang,
                        ..Default::default()
                    });
                }
                "/help" => return Ok(menu(lang)),
                "/calendar" | "/next" => return Ok(next(lang).await),
                "/decide" => return decisions(&scope, lang).await,
                "/goals" | "/finances" => {
                    return overview(&scope, &ledger::read(&scope).await?, cmd == "/finances", lang).await;
                }
                "/idea" => {
                    return save_idea(
                        scope,
                        id,
                        Entry::Idea {
                            name: args.into(),
                            saved_check: None,
                            task: None,
                            trip: None,
                        },
                        lang,
                        None,
                    )
                    .await;
                }
                "/dates" => {
                    let days: Vec<_> = args.split_whitespace().collect();
                    return Ok(match days.as_slice() {
                        [day] => agenda(&scope, day, day, lang).await,
                        [first, last] => agenda(&scope, first, last, lang).await,
                        _ => plain("Use /dates followed by one or two YYYY-MM-DD dates."),
                    });
                }
                "/afford" => {
                    d.switch_task(false);
                    let Some(v) = intake::parse_euros(args).filter(|v| price(*v)) else {
                        return prompt("check", lang);
                    };
                    trial = Some(buy(v, "Purchase".into()));
                }
                "/holiday" => {
                    d.switch_task(true);
                    trial = holiday(args);
                    if trial.is_none() {
                        return prompt("trip", lang);
                    }
                }
                "/ask" if !args.is_empty() => (),
                _ => return Ok(menu(lang)),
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
        if d.prompt == Prompt::Idea && intake::conversation::short_follow_up(text).is_none() {
            return idea(text.clone(), lang).await;
        }
        if let Some(value) = intake::parse_euros(text).filter(|v| price(*v)) {
            if let Some(plan) = &d.limits {
                let quote = if plan.awaiting_count() && text.trim().parse::<u8>().is_ok() {
                    text.clone()
                } else {
                    intake::euros(value)
                };
                let line = intake::prices::Line::read(scope.actor_id, &(quote, None, None));
                let aside = topic.as_ref().and_then(|v| crypt::decrypt::<Aside>(v).ok());
                if let Some(mut answer) =
                    limits::preview(&scope, id, &[line], &d, aside.as_ref(), &Help::Terms { facts: vec![] }).await?
                {
                    answer.carry(d.previews, id, vec![])?;
                    return Ok(answer);
                }
            }
            if let Some(mut list) = d.basket.take() {
                if list.needs_price() {
                    return list.priced(&scope, id, &d, value).await;
                }
                if list.supply(value, scope.actor_id, id) {
                    return together(&ledger::read(&scope).await?, id, list, lang, false);
                }
                d.basket = Some(list);
                return Ok(d.repair(false).unwrap_or_else(|| costs::unknown(lang)));
            }
            if d.other.is_some() && matches!(d.prompt, Prompt::None | Prompt::Destination) {
                return respond(
                    scope,
                    id,
                    chat::new_price(value),
                    intake::Checks::default(),
                    d,
                    "",
                    true,
                )
                .await;
            }
            trial = d.amount(value);
            if trial.is_none() {
                let amount = lang.amount(value);
                return plain(say!(
                    lang,
                    "Should I check {amount} as a purchase or as a trip?",
                    "Is {amount} voor een aankoop of een reis?",
                    "Is {amount} vir ’n aankoop of ’n reis?"
                ))
                .row(vec![
                    button(
                        lang.pick("Check purchase", "Aankoop checken", "Gaan aankoop na"),
                        "as_buy",
                    ),
                    button(lang.pick("Plan a trip", "Reis plannen", "Beplan ’n reis"), "as_trip"),
                ])
                .remember(Discussion {
                    language: lang,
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
    let evidence = intake::read(input).await?;
    addressed(scope, id, vec![(scope.actor_id, evidence)], d, topic).await
}

pub(in crate::household) async fn participate(
    scope: Scope,
    id: i64,
    messages: Vec<(i64, Input)>,
    previous: Option<String>,
    recent: bool,
    topic: Option<String>,
) -> Result<Option<Answer>> {
    if !home::agent() || !scope.is_current().await? {
        return Ok(None);
    }
    let mut evidence = Vec::with_capacity(messages.len());
    for (actor, input) in messages {
        evidence.push((actor, intake::read(input).await?));
    }
    let d = previous.as_deref().and_then(discussion).unwrap_or_default();
    conversation(scope, id, evidence, d, false, recent, topic).await
}

pub(crate) async fn web(scope: Scope, id: i64, evidence: intake::Evidence, context: Context) -> Result<Answer> {
    let text = &evidence.0;
    if evidence.1.is_none() && evidence.2.is_none() {
        let command = text.starts_with('/');
        if command
            || intake::parse_euros(text).is_some()
            || valid_date(text)
            || context
                .previous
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
            return Box::pin(answer(scope, id, input, context)).await;
        }
    }
    let mut d = context.previous.as_deref().and_then(discussion).unwrap_or_default();
    if context.explicit && d.prompt != Prompt::Destination {
        d.other = None;
    }
    addressed(scope, id, vec![(scope.actor_id, evidence)], d, context.topic).await
}

async fn addressed(
    scope: Scope,
    id: i64,
    messages: Vec<(i64, intake::Evidence)>,
    d: Discussion,
    topic: Option<String>,
) -> Result<Answer> {
    let lang = d.language;
    let photo = messages.iter().any(|(_, (_, _, image))| image.is_some());
    let voice = messages.iter().any(|(_, (_, words, _))| words.is_some());
    let answer = Box::pin(conversation(scope, id, messages, d, true, false, topic)).await?;
    Ok(answer.unwrap_or_else(|| {
        plain(if photo {
            lang.pick(
                "I couldn’t pick out a single price. What total in euros should I check?",
                "Ik zie geen duidelijke totaalprijs. Welk bedrag in euro’s zal ik checken?",
                "Ek kan nie die totaal uitmaak nie. Watter bedrag in euro moet ek nagaan?",
            )
        } else if voice {
            lang.pick(
                "I got your voice note. Which date, amount or goal should I check?",
                "Ik heb je spraakbericht ontvangen. Welke datum, welk bedrag of welk doel zal ik checken?",
                "Ek het jou stemboodskap gekry. Watter datum, bedrag of doel moet ek nagaan?",
            )
        } else {
            lang.pick(
                "What date, amount or goal should we look at?",
                "Welke datum, welk bedrag of welk doel zullen we bekijken?",
                "Na watter datum, bedrag of doel moet ons kyk?",
            )
        })
    }))
}

// An itemised price and a time can come from different partners in the same turn.
async fn include_time(
    mut answer: Answer,
    scope: Scope,
    id: i64,
    request: Help,
    aside: Option<Aside>,
    lang: Language,
    lines: &[intake::prices::Line],
) -> Result<Answer> {
    if answer.aside.is_some() {
        return Ok(answer);
    }
    let check = if let Help::Outing(mut q) = request
        && (q.start.is_some() || q.same_time)
    {
        q.price = None;
        q.checks
            .uncertain
            .retain(|f| !matches!(f, intake::Field::Amount | intake::Field::Currency));
        Some(outing(scope, id, q, None, aside, lang).await?)
    } else if let Some(when) = slots::paired_window(lines) {
        slots::bounded(&scope, when, None, lang).await?
    } else {
        None
    };
    if let Some(check) = check {
        answer.text = format!("{}\n{}", check.text, answer.text);
        answer.aside = check.aside;
    }
    Ok(answer)
}

async fn outing(
    scope: Scope,
    id: i64,
    request: intake::conversation::Outing,
    paused: Option<i64>,
    aside: Option<Aside>,
    lang: Language,
) -> Result<Answer> {
    let intake::conversation::Outing {
        day,
        mut start,
        mut end,
        same_time,
        name,
        price: cost,
        per_person,
        checks,
    } = request;
    use intake::Field;
    if same_time
        && let Some(Aside::Slot {
            start: previous,
            end: until,
            ..
        }) = aside
    {
        start = Some(previous);
        end = until;
    }
    let mut slot = None;
    let mut answer = if checks.uncertain.contains(&Field::Date) {
        which_dates(lang)
    } else if checks
        .uncertain
        .iter()
        .any(|f| matches!(f, Field::Time | Field::EndTime))
    {
        chat_reply(intake::conversation::Topic::WhichTime, false, lang)
    } else if let Some(hour) = &start {
        match calendar::check_time(&scope, &day, hour, end.as_deref(), None, lang).await {
            Ok((text, free)) => {
                if let Some(until) = &end {
                    slot = Some(watch::Slot {
                        day: day.clone(),
                        from: hour.clone(),
                        until: until.clone(),
                        free,
                    });
                }
                let mut answer = plain(text);
                answer.aside = Some(Aside::Slot {
                    date: day,
                    start: hour.clone(),
                    end,
                });
                answer
            }
            Err(_) => unavailable_calendar(lang),
        }
    } else {
        agenda(&scope, &day, &day, lang).await
    };
    let unsure = checks
        .uncertain
        .iter()
        .any(|f| matches!(f, Field::Amount | Field::Currency));
    if cost.is_some() || unsure {
        let name = name
            .filter(|s| name_ok(s))
            .unwrap_or_else(|| lang.pick("Outing", "Uitje", "Uitstappie").into());
        let mut d = Discussion {
            language: lang,
            paused,
            slot,
            ..Default::default()
        };
        let value = cost
            .and_then(|s| intake::parse_euros(&s.text))
            .filter(|v| price(*v) && !unsure);
        if let Some(value) = value {
            if per_person {
                let mut both = together(
                    &ledger::read(&scope).await?,
                    id,
                    Basket::per_person(value, scope.actor_id, id),
                    lang,
                    false,
                )?;
                both.text = format!("{}\n{}", answer.text, both.text);
                both.aside = answer.aside;
                return Ok(both);
            }
            d.replace(buy(value, name));
            let mut check = render(&scope, &ledger::read(&scope).await?, id, d, "").await?;
            check.text = format!(
                "{}\n{} {}",
                answer.text,
                lang.pick(
                    "If that’s the total paid today,",
                    "Als dit het totaal is dat jullie vandaag betalen,",
                    "As dit die totaal is wat julle vandag betaal,"
                ),
                check.text
            );
            check.aside = answer.aside;
            answer = check;
        } else if !checks
            .uncertain
            .iter()
            .any(|f| matches!(f, Field::Date | Field::Time | Field::EndTime))
        {
            d.reference = id;
            let mut question = clarify(d, Prompt::Purchase(name), ask_for(&Prompt::Total, lang), vec![])?;
            question.text = format!("{} {}", answer.text, question.text);
            question.aside = answer.aside;
            answer = question;
        }
    }
    Ok(answer)
}

fn resolve_reference(request: Help, reference: Option<&str>, d: &Discussion, aside: Option<&Aside>) -> Help {
    use intake::conversation::Topic;
    let Some(text) = reference else { return request };
    let unpriced = match &request {
        Help::Plan { question, checks }
            if question.amount.is_none()
                && (question.name.is_none() || question.ask == Ask::Summary)
                && purchase_only(question)
                && checks.uncertain.is_empty()
                && checks.missing.is_empty() =>
        {
            Some(question.ask)
        }
        _ => None,
    };
    let mentions = |term: &&str| intake::locate(text, term).is_some();
    if matches!(aside, Some(Aside::Bill(_)))
        && (matches!(
            request,
            Help::Lookup { topic: Lookup::Bills }
                | Help::Follow { action: Follow::Why }
                | Help::Bill {
                    name: None,
                    detail: BillDetail::Summary
                }
        ) || matches!(unpriced, Some(Ask::Summary | Ask::FollowUp))
            || matches!(request, Help::Chat { .. })
                && ["allow", "allowed", "included", "counted", "meegenomen", "ingereken"]
                    .iter()
                    .any(mentions))
        && ["forecast", "prognose", "voorspelling"].iter().any(mentions)
        && ["it", "that", "die", "dit", "dat"].iter().any(mentions)
    {
        return Help::Bill {
            name: None,
            detail: BillDetail::Forecast,
        };
    }
    if unpriced == Some(Ask::Summary) {
        return Help::Lookup { topic: Lookup::Goals };
    }
    if let Some(pair) = &d.basket
        && let Some(action) = intake::conversation::pair_reference(text, pair.each)
        && (matches!(
            request,
            Help::Lookup {
                topic: Lookup::SpendingRoom | Lookup::Payday
            } | Help::Chat {
                topic: Topic::WhichPrices | Topic::FinalTotal
            } | Help::Follow {
                action: Follow::PriceLimit
            }
        ) || matches!(unpriced, Some(Ask::Afford | Ask::FollowUp)))
    {
        return Help::Follow { action };
    }
    request
}

async fn conversation(
    scope: Scope,
    id: i64,
    messages: Vec<(i64, intake::Evidence)>,
    mut d: Discussion,
    addressed: bool,
    recent: bool,
    topic: Option<String>,
) -> Result<Option<Answer>> {
    if d.prompt == Prompt::Destination
        && let [(_, (text, None, None))] = messages.as_slice()
        && let (Some((first, _)), Some((second, _))) = (d.named_trip(), &d.other)
        && (first.eq_ignore_ascii_case(text.trim()) || second.eq_ignore_ascii_case(text.trim()))
    {
        let use_second = second.eq_ignore_ascii_case(text.trim());
        return d.choose_trip(scope, id, use_second).await.map(Some);
    }
    let voice = matches!(messages.last(), Some((_, (_, Some(_), _))));
    let mut aside: Option<Aside> = topic.as_deref().and_then(|value| crypt::decrypt(value).ok());
    let clear = messages
        .last()
        .and_then(|(_, message)| intake::conversation::clear_reference(message));
    let question = clear.is_some_and(|s| s.contains('?'));
    let reference = clear.filter(|_| messages.len() == 1).map(str::to_lowercase);
    let lines: Vec<_> = messages
        .iter()
        .map(|(actor, input)| intake::prices::Line::read(*actor, input))
        .collect();
    let line = lines.last().ok_or_else(unavailable)?;
    if lines.len() == 1
        && line.clear
        && (addressed || question)
        && !d.follow_up_lookups.is_empty()
        && matches!(
            line.text.as_str(),
            "and the other question"
                | "what about the other question"
                | "and my other question"
                | "en de andere vraag"
                | "en die ander vraag"
        )
    {
        let lang = intake::conversation::quick_language(&line.text).unwrap_or(d.language);
        d.language = lang;
        let mut answer = plain("");
        answer.add_lookups(&scope, &d.follow_up_lookups, lang).await?;
        return answer.remember(d).map(Some);
    }
    let previews = d.previews.clone();
    // A bare yes or no answers only the last direct question about an extra, never an approval.
    if addressed
        && !question
        && lines.len() == 1
        && line.clear
        && matches!(aside, Some(Aside::Extra))
        && let Some(add) = match line.text.as_str() {
            "yes" | "yep" | "ja" => Some(true),
            "no" | "nope" | "nee" => Some(false),
            _ => None,
        }
    {
        let mut answer = costs::confirm_extra(&scope, id, &d, add).await?;
        answer.carry(previews, id, vec![])?;
        return Ok(Some(answer));
    }
    if !line.prices.is_empty() && limits::new_topic(line) {
        d.reset();
        aside = None;
    }
    let returning_option = lines.len() == 1 && d.basket.as_ref().is_some_and(|b| b.returning_to_option(line));
    if returning_option
        && line.prices.is_empty()
        && !costs::adding(line)
        && let Some((language, _)) = context::return_to(&line.text)
    {
        if !d.basket.as_mut().is_some_and(|b| b.return_to_option(line)) {
            return Ok(addressed.then(|| no_preview(language)));
        }
        d.language = language;
        let mut answer = d.recheck(scope, id, line).await?;
        answer.carry(previews, id, vec![])?;
        return Ok(Some(answer));
    }
    if let Some(target) = d.referenced(line).filter(|_| !returning_option) {
        let Some(mut found) = target.load().await? else {
            return Ok(addressed.then(|| plain(EXPIRED)));
        };
        found.language = intake::conversation::quick_language(&line.text).unwrap_or(d.language);
        found.previews = previews.clone();
        d = found;
        aside = None;
        if line.prices.is_empty()
            && (context::return_to(&line.text).is_some() || line.has(&["redo that", "can you redo", "check again"]))
        {
            let mut answer = d.recheck(scope, id, line).await?;
            answer.carry(previews, id, vec![])?;
            return Ok(Some(answer));
        }
    } else if line.clear
        && !returning_option
        && !line.prices.is_empty()
        && ["back to ", "terug naar ", "terug na "]
            .iter()
            .any(|prefix| line.text.starts_with(prefix))
        && !line.has(&[
            "original",
            "first one",
            "second one",
            "earlier",
            "eerste",
            "oorspronkelijke",
        ])
        && d.named_trip().is_none()
    {
        return Ok(addressed.then(|| no_preview(d.language)));
    }
    if let Some(text) = clear
        && line.prices.is_empty()
        && (addressed && messages.len() == 1 || !addressed && (d.paused.is_some() || d.other.is_some()))
        && let Some((language, name)) = context::return_to(text)
    {
        d.language = language;
        let answer = d.back(scope, id, Follow::Back, Some(&name)).await?;
        return Ok((addressed || answer.context.is_some()).then_some(answer));
    }
    if let Some(text) = &reference
        && d.answer_price_kind(text)
    {
        return render(&scope, &ledger::read(&scope).await?, id, d, "").await.map(Some);
    }
    if let Some(basket) = &d.basket
        && let Some(text) = &reference
        && let Some(item) = basket.pick(text)
    {
        return basket.choose(&scope, id, &d, item, line, &[]).await.map(Some);
    }
    let focus = d.focus_with_previews(line);
    let reading = intake::conversation::listen(messages, &focus, recent, addressed, aside.as_ref()).await?;
    // A direct question can still have a fully evidenced answer when the model abstains.
    let abstained = reading.is_none();
    if abstained && !addressed {
        return Ok(None);
    }
    let reading = reading.unwrap_or_else(|| intake::conversation::Reading {
        request: Help::Chat {
            topic: intake::conversation::Topic::FinalTotal,
        },
        continuing: false,
        photo: false,
        suggest: false,
        also: None,
        language: intake::conversation::quick_language(&line.text),
    });
    let lang = reading.language.unwrap_or(d.language);
    d.language = lang;
    if !addressed && status::give_space(line, question, reading.suggest, &reading.request) {
        return Ok(None);
    }
    if let Some(pause) = status::Pause::from_line(line) {
        if !addressed {
            return Ok(None);
        }
        d.wait = Some(pause);
        return pause.acknowledge(lang).remember(d).map(Some);
    }
    if let Some(pause) = lines.iter().rev().skip(1).find_map(status::Pause::from_line) {
        d.wait = Some(pause);
    }
    if reading.photo && addressed && lines.len() == 1 {
        if let Some(answer) = payments::photo_split(&scope, id, lang, &reading.request).await? {
            return Ok(Some(answer));
        }
        if let Some((plan, text)) = limits::Plan::photo_rate(line.actor, &reading.request, lang) {
            return plain(text)
                .remember(Discussion {
                    reference: id,
                    limits: Some(plan),
                    language: lang,
                    ..Default::default()
                })
                .map(Some);
        }
    }
    let mut also = reading.also.unwrap_or_default();
    let request = resolve_reference(reading.request, reference.as_deref(), &d, aside.as_ref());
    let mut response = if let Some((topic, answer)) =
        questions::named(&scope, line, aside.as_ref(), &request, lang).await?
    {
        also.retain(|t| *t != topic);
        answer
    } else if let Some(answer) = explore::preview(&scope, &lines, &d, &request).await? {
        answer
    } else if let Some(answer) = costs::charges::preview(&scope, id, &lines, &d, &request).await? {
        also.retain(|topic| *topic != Lookup::SpendingRoom);
        include_time(answer, scope, id, request, aside, lang, &lines).await?
    } else if let Some(answer) = limits::preview(&scope, id, &lines, &d, aside.as_ref(), &request).await? {
        if costs::confirmed_extra(line).is_some() {
            also.retain(|topic| *topic != Lookup::SpendingRoom);
        }
        include_time(answer, scope, id, request, aside, lang, &lines).await?
    } else if let Some(answer) = status::preview(&scope, id, line, &d, &request).await? {
        also.retain(|topic| *topic != Lookup::Goals);
        answer
    } else if let Some(answer) = slots::preview(scope, id, line, &d, aside.as_ref(), &request).await? {
        also.retain(|topic| *topic != Lookup::SpendingRoom && *topic != Lookup::NextEvent);
        answer
    } else if let Some(answer) = payments::preview(&scope, id, line, &d, &request).await? {
        answer
    } else if let Some(answer) = costs::preview(&scope, id, &lines, &d, &request, reading.continuing).await? {
        also.retain(|topic| *topic != Lookup::SpendingRoom);
        include_time(answer, scope, id, request, aside, lang, &lines).await?
    } else if abstained && !matches!(request, Help::Bill { .. }) {
        return Ok(d.repair(matches!(aside, Some(Aside::Retry))));
    } else {
        match request {
            Help::Lookup { topic: Lookup::Goals } if let Some(text) = &reference => {
                also.retain(|topic| *topic != Lookup::Goals);
                goal_summary(&scope, id, text, d).await?
            }
            Help::Lookup { topic } => {
                also.retain(|other| *other != topic);
                lookup(&scope, topic, None, lang).await?
            }
            Help::Dates { first, last, .. } => agenda(&scope, &first, last.as_ref().unwrap_or(&first), lang).await,
            Help::Chat { topic } => chat_reply(topic, voice, lang),
            Help::Bill { name, detail } => {
                if also.contains(&Lookup::Bills)
                    && reference.as_deref().is_some_and(|s| {
                        !["bills", "total", "totaal", "rekeningen", "rekeninge"]
                            .iter()
                            .any(|term| intake::locate(s, term).is_some())
                    })
                {
                    also.retain(|topic| *topic != Lookup::Bills);
                }
                let name = name.or(match aside {
                    Some(Aside::Bill(bill)) => Some(bill),
                    _ => None,
                });
                lookup(
                    &scope,
                    Lookup::Bills,
                    Some((name.as_deref().unwrap_or_default(), detail)),
                    lang,
                )
                .await?
            }
            Help::Outing(request) => {
                if request.price.is_some() {
                    also.retain(|topic| *topic != Lookup::SpendingRoom);
                }
                outing(scope, id, request, d.pause_for(false), aside, lang).await?
            }
            Help::ForTwo { unit } => {
                let value = match (unit, d.current) {
                    (Some(span), _) => intake::parse_euros(&span.text).ok_or_else(unavailable)?,
                    (
                        None,
                        Some(Inquiry::Buy {
                            amount,
                            reservation: None,
                            ..
                        }),
                    ) if d.prompt == Prompt::None => amount,
                    _ => return Ok(addressed.then(|| chat_reply(intake::conversation::Topic::FinalTotal, voice, lang))),
                };
                together(
                    &ledger::read(&scope).await?,
                    id,
                    Basket::per_person(value, scope.actor_id, id),
                    lang,
                    false,
                )?
            }
            Help::Terms { .. } | Help::Explore { .. } => costs::unknown(lang),
            Help::Status { .. } => no_preview(lang),
            Help::Together { .. } | Help::Costs { .. } | Help::Revise { .. } | Help::PickItem { .. } => {
                chat_reply(intake::conversation::Topic::WhichPrices, voice, lang)
            }
            Help::Idea { name } if name_ok(&name) => {
                let mut idea = idea(name, lang).await?;
                idea.useful_warning = true;
                idea
            }
            Help::Idea { .. } => return Ok(None),
            Help::Follow { action } => {
                if matches!(action, Follow::PerPersonLimit | Follow::PriceLimit | Follow::Both) {
                    also.retain(|topic| *topic != Lookup::SpendingRoom);
                }
                follow(scope, id, d, action).await?
            }
            Help::Plan { question, checks } => {
                if question.ask == Ask::Afford && question.amount.is_some() && checks.missing.is_empty() {
                    also.retain(|topic| *topic != Lookup::SpendingRoom);
                }
                let view = if reading.suggest {
                    "suggest"
                } else if reading.photo {
                    "photo"
                } else {
                    ""
                };
                respond(scope, id, question, checks, d, view, reading.continuing).await?
            }
        }
    };
    response.language = lang;
    if !addressed
        && (reading.suggest && !response.useful_warning
            || response.text == clarification(lang)
            || response.text == BOARD)
    {
        return Ok(None);
    }
    let answered = response.add_lookups(&scope, &also, lang).await?;
    response.carry(previews, id, answered)?;
    response.limit_text();
    Ok(Some(response))
}

async fn respond(
    scope: Scope,
    id: i64,
    mut question: Question,
    mut checks: intake::Checks,
    mut d: Discussion,
    view: &str,
    continuing: bool,
) -> Result<Answer> {
    let l = ledger::read(&scope).await?;
    let state = &l.state;
    let lang = d.language;
    match question.ask {
        Ask::Summary => return overview(&scope, &l, false, lang).await,
        Ask::Bought => {
            if let Some(Inquiry::Buy { name, amount, .. }) = &d.current {
                if question
                    .name
                    .as_ref()
                    .is_some_and(|item| !item.eq_ignore_ascii_case(name))
                {
                    return Ok(plain(lang.pick(
                        "That’s a different item. Which purchase do you mean?",
                        "Dat is een ander artikel. Welke aankoop bedoel je?",
                        "Dit is ’n ander item. Watter aankoop bedoel jy?",
                    )));
                }
                if !checks.missing.is_empty() || question.amount.is_some_and(|v| !price(v)) {
                    return clarify(d, Prompt::Paid, ask_for(&Prompt::Paid, lang), vec![]);
                }
                if let Some(paid) = question.amount.filter(|v| v != amount) {
                    let choices = vec![*amount, paid];
                    return clarify(d, Prompt::Paid, ask_for(&Prompt::Paid, lang), choices);
                }
            }
            return purchase_confirmation(id, d, &l);
        }
        Ask::Paid | Ask::Refund | Ask::Reserve | Ask::Skip => return Ok(board_only(lang)),
        _ => (),
    }
    if d.other
        .as_ref()
        .is_some_and(|(name, _)| question.name.as_ref().is_some_and(|n| name.eq_ignore_ascii_case(n)))
        && matches!(question.ask, Ask::FollowUp | Ask::Holiday)
        && let Some(other) = d.other_trip().await?
    {
        d = other;
    }
    // Determine the task before pausing the old one, even if “afford” referred to a holiday.
    if question.ask == Ask::Afford
        && (question.travel_start.is_some()
            || question.travel_end.is_some()
            || question.name.as_deref().is_some_and(intake::trip_label))
    {
        question.ask = Ask::Holiday;
    }
    if let Prompt::Purchase(name) = &d.prompt
        && matches!(question.ask, Ask::FollowUp | Ask::Afford)
    {
        question.ask = Ask::Afford;
        question.name.get_or_insert_with(|| name.clone());
    }
    let previous = d.named_trip();
    let paused = d.pause_for(question.ask == Ask::Holiday);
    if view == "photo" && !continuing {
        d.reset();
    } else {
        d.resolve_trip(&mut question, &checks, continuing);
    }
    if matches!(question.ask, Ask::Afford | Ask::Holiday) && d.current.is_none() {
        d.paused = paused;
    }
    if question.ask == Ask::Holiday
        && let Some((name, id)) = previous
        && question
            .name
            .as_ref()
            .is_some_and(|n| !name.eq_ignore_ascii_case(n) && !intake::trip_label(n))
    {
        d.other = Some((name, id));
    }
    if question.ask == Ask::FollowUp
        && question.name.as_deref().is_none_or(intake::trip_label)
        && matches!(d.prompt, Prompt::None | Prompt::Destination)
        && checks.missing.is_empty()
        && let (Some((first, _)), Some((second, _))) = (d.named_trip(), &d.other)
        && d.other_trip().await?.is_some()
    {
        let text = if let Some(value) = question.amount.filter(|v| price(*v)) {
            let amount = lang.amount(value);
            say!(
                lang,
                "Is {amount} for {first} or {second}?",
                "Is {amount} voor {first} of {second}?",
                "Is {amount} vir {first} of {second}?"
            )
        } else {
            say!(
                lang,
                "Is that for {first} or {second}?",
                "Is dat voor {first} of {second}?",
                "Is dit vir {first} of {second}?"
            )
        };
        d.prompt = Prompt::Destination;
        d.pending_edit = Some((question, checks.next_week));
        d.choices.clear();
        return plain(text)
            .row(vec![button(&first, "trip0"), button(second, "trip1")])
            .remember(d);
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
    if checks.next_week && next_week(&mut question, &d).is_none() {
        checks.missing.push(Prompt::Start);
    }
    if question.ask == Ask::Afford && question.name.is_none() && d.current.as_ref().and_then(trip).is_some() {
        question.ask = Ask::FollowUp;
    }
    if question.ask == Ask::FollowUp && d.current.is_none() {
        return Ok(no_preview(lang));
    }
    let holiday = question.ask == Ask::Holiday
        || question.travel_start.is_some()
        || question.travel_end.is_some()
        || question.ask == Ask::FollowUp && d.current.as_ref().and_then(trip).is_some();
    if !holiday && (question.ask == Ask::Afford && question.amount.is_none() || !checks.missing.is_empty()) {
        let name = question
            .name
            .filter(|s| name_ok(s))
            .or_else(|| match &d.current {
                Some(Inquiry::Buy { name, .. }) => Some(name.clone()),
                _ => None,
            })
            .unwrap_or_else(|| "Purchase".into());
        d.reference = id;
        return clarify(d, Prompt::Purchase(name), ask_for(&Prompt::Total, lang), checks.choices);
    }
    let Some(mut inquiry) = plan(state, question, d.current.clone()) else {
        return plain(clarification(lang)).row(vec![button("Menu", "menu")]).remember(d);
    };
    if !checks.missing.is_empty()
        && let Inquiry::Compare(Edit::Holiday { mut rule, mut cushion }) | Inquiry::Trip { mut rule, mut cushion } =
            inquiry
    {
        for term in &checks.missing {
            match term {
                Prompt::Total => rule.target = None,
                Prompt::Deposit => rule.deposit = None,
                Prompt::Cushion => cushion = None,
                Prompt::DepositBy => rule.deposit_by = None,
                Prompt::Deadline => rule.deadline = None,
                Prompt::Start => rule.travel_start = None,
                Prompt::End => rule.travel_end = None,
                _ => (),
            }
        }
        inquiry = Inquiry::Trip { rule, cushion };
        d.replace(inquiry);
        let mut missing = checks.missing.into_iter();
        let term = missing.next().ok_or_else(unavailable)?;
        d.reference = id;
        d.pending.extend(missing);
        let text = ask_for(&term, lang);
        return clarify(d, term, text, checks.choices);
    }
    d.replace(inquiry);
    render(&scope, &l, id, d, view).await
}
