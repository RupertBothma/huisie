//! An explicitly saved idea may be checked again without replaying the conversation.
use super::*;
use crate::household::{alerts, playground};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Slot {
    pub day: String,
    pub from: String,
    pub until: String,
    pub free: bool,
}

#[derive(Serialize, Deserialize)]
pub(in crate::household) struct Idea {
    pub goal: i64,
    pub language: Language,
    name: String,
    price: i64,
    slot: Option<Slot>,
}

pub(super) fn task(lang: Language, price: i64) -> String {
    format!(
        "{} {}",
        lang.pick("Check the price of", "Controleer de prijs van", "Gaan die prys na van"),
        lang.amount(price)
    )
}

impl Idea {
    fn from_preview(d: &Discussion) -> Option<Self> {
        let Inquiry::Buy {
            name,
            amount,
            reservation: None,
        } = d.current.as_ref()?
        else {
            return None;
        };
        if d.basket.is_some() || d.prompt != Prompt::None {
            return None;
        }
        Some(Self {
            goal: d.saved?,
            name: name.clone(),
            price: *amount,
            language: d.language,
            slot: d.slot.clone(),
        })
    }

    fn matches(&self, ledger: &ledger::Ledger) -> bool {
        !ledger.demo
            && ledger.state.cards.iter().any(|card| {
                card.rule.id == self.goal
                    && card.rule.status == Stage::Idea
                    && card.rule.name == self.name
                    && card.task.as_deref() == Some(&task(self.language, self.price))
            })
    }

    pub(in crate::household) fn expires(&self) -> Result<i64> {
        let limit = wall_now() + 30 * 86400;
        match &self.slot {
            Some(s) => Ok(limit.min(calendar::instant(&s.day, &s.from).ok_or_else(unavailable)?)),
            None => Ok(limit),
        }
    }

    // None retires a changed idea. Unknown figures or an unreadable calendar never give a green light.
    pub(in crate::household) async fn ready(&self, scope: &Scope) -> Result<Option<bool>> {
        let ledger = ledger::read(scope).await?;
        if !self.matches(&ledger) {
            return Ok(None);
        }
        if !ledger
            .purchase(self.price, None)
            .is_ok_and(|p| p.fits == Some(true) && !p.at_risk)
        {
            return Ok(Some(false));
        }
        if let Some(slot) = &self.slot {
            let (_, free) =
                calendar::check_time(scope, &slot.day, &slot.from, Some(&slot.until), None, self.language).await?;
            if !free || ledger::read(scope).await?.revision != ledger.revision {
                return Ok(Some(false));
            }
        }
        Ok(Some(true))
    }
}

pub(super) async fn offer(scope: Scope, d: Discussion, mut answer: Answer) -> Result<Answer> {
    let Some(idea) = Idea::from_preview(&d) else {
        return Ok(answer);
    };
    let lang = d.language;
    let ledger = ledger::read(&scope).await?;
    if !idea.matches(&ledger) || idea.expires()? <= wall_now() {
        return Ok(answer);
    }
    let recheck = button(
        lang.pick("What changed?", "Wat is veranderd?", "Wat het verander?"),
        "recheck",
    );
    if playground::enabled() {
        return answer.row(vec![recheck]).remember(d);
    }
    let blocked = ledger
        .purchase(idea.price, None)
        .is_ok_and(|p| p.fits == Some(false) || p.at_risk);
    if !blocked && idea.slot.as_ref().is_none_or(|slot| slot.free) {
        return answer.row(vec![recheck]).remember(d);
    }
    let price = lang.amount(idea.price);
    let condition = match &idea.slot {
        Some(s) => format!("{price} · {} {}–{}", s.day, s.from, s.until),
        None => say!(
            lang,
            "{price} · budget only",
            "{price} · alleen budget",
            "{price} · net begroting"
        ),
    };
    answer.text.push_str(&say!(
        lang,
        "\n{condition}. Want one alert if it fits in the next 30 days?",
        "\n{condition}. Eén melding als dit binnen 30 dagen lukt?",
        "\n{condition}. Een kennisgewing as dit binne 30 dae werk?"
    ));
    answer
        .row(vec![
            button(
                lang.pick("Tell us when it fits", "Meld als het past", "Sê wanneer dit pas"),
                "watch",
            ),
            recheck,
        ])
        .remember(d)
}

pub(super) async fn act(scope: Scope, id: i64, d: Discussion, action: &str) -> Result<Answer> {
    let Some(idea) = Idea::from_preview(&d) else {
        return Ok(plain(EXPIRED));
    };
    let lang = d.language;
    let ledger = ledger::read(&scope).await?;
    if !idea.matches(&ledger) || idea.expires()? <= wall_now() {
        return Ok(plain(EXPIRED));
    }
    if action == "recheck" {
        if let Some(card) = ledger.state.cards.iter().find(|c| c.rule.id == idea.goal)
            && let Some(quote) = status::Quote::read(&scope, card).await?
        {
            return quote.recheck(&scope, &ledger, card, id, lang).await;
        }
        let mut answer = render(&scope, &ledger, id, d, "").await?;
        if let Some(slot) = idea.slot {
            let text = calendar::check_time(&scope, &slot.day, &slot.from, Some(&slot.until), None, lang)
                .await
                .map(|(text, _)| text)
                .unwrap_or_else(|_| unavailable_calendar(lang).text);
            answer.text = format!("{text}\n{}", answer.text);
        }
        return Ok(answer);
    }
    let Some(cancel) = alerts::watch_idea(&idea).await? else {
        return Ok(plain(lang.pick(
            "No alert set. Both partners need to send /notifications first, then tap again.",
            "Geen melding ingesteld. Stuur allebei /notifications en tik opnieuw.",
            "Geen kennisgewing gestel nie. Stuur albei /notifications en tik weer.",
        )));
    };
    Ok(plain(lang.pick(
        "I’ll send one board link if it fits, for up to 30 days. /stop cancels all alerts.",
        "Ik stuur één link als het lukt, maximaal 30 dagen. /stop stopt alle meldingen.",
        "Ek sal een skakel stuur as dit werk, vir tot 30 dae. /stop kanselleer alle kennisgewings.",
    ))
    .row(vec![button(
        lang.pick(
            "Cancel this alert",
            "Deze melding stoppen",
            "Kanselleer dié kennisgewing",
        ),
        &format!("unwatch:{cancel}"),
    )]))
}
