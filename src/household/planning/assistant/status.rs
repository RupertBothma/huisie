//! Answer from confirmed household records. Conversation alone cannot constitute a vote.
use super::*;
use intake::prices::Line;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Quote {
    date: String,
    amount: i64,
    gap: Option<i64>,
    slot: Option<watch::Slot>,
}

impl Quote {
    pub fn new(l: &ledger::Ledger, p: &forecast::Purchase, slot: Option<watch::Slot>) -> Self {
        Self {
            date: l.state.today.clone(),
            amount: p.amount,
            gap: p.maximum.filter(|_| !p.at_risk).map(|limit| (p.amount - limit).max(0)),
            slot,
        }
    }

    pub(super) async fn read(scope: &Scope, card: &Card) -> Result<Option<Self>> {
        let id = card.rule.id;
        let payload = db::query!(
            "SELECT saved_check FROM goals WHERE chat_id={scope.chat_id} AND id={id} AND status='idea' AND saved_check IS NOT NULL"
        ).scalar::<String>().await?;
        Ok(payload
            .and_then(|payload| crypt::decrypt::<Self>(&payload).ok())
            .filter(|q| {
                price(q.amount)
                    && [Language::English, Language::Dutch, Language::Afrikaans]
                        .into_iter()
                        .any(|l| card.task.as_deref() == Some(watch::task(l, q.amount).as_str()))
            }))
    }

    fn was(&self, lang: Language) -> String {
        let date = day(&self.date).map_or_else(|_| self.date.clone(), |d| lang.date(d, "%-d %b"));
        let before = match self.gap {
            Some(0) => lang
                .pick("within budget", "binnen budget", "binne die begroting")
                .to_owned(),
            Some(value) => {
                let gap = lang.amount(value);
                say!(
                    lang,
                    "{gap} over the safe limit",
                    "{gap} boven de veilige grens",
                    "{gap} bo die veilige perk"
                )
            }
            None => lang
                .pick("budget unconfirmed", "budget onzeker", "begroting onseker")
                .into(),
        };
        let mut line = say!(
            lang,
            "When saved on {date} · {before}",
            "Bewaard op {date} · {before}",
            "Gestoor op {date} · {before}"
        );
        if let Some(slot) = &self.slot {
            line.push_str(if slot.free {
                lang.pick(" · slot clear", " · vrij", " · oop")
            } else {
                lang.pick(" · slot busy", " · bezet", " · besig")
            })
        }
        line
    }

    pub(super) async fn recheck(
        &self,
        scope: &Scope,
        l: &ledger::Ledger,
        card: &Card,
        id: i64,
        lang: Language,
    ) -> Result<Answer> {
        let mut detail = self.was(lang);
        let mut slot = None;
        let latest;
        let mut ledger = l;
        if let Some(s) = &self.slot {
            let line = if calendar::instant(&s.day, &s.from).is_none_or(|t| t <= domain_now()) {
                lang.pick(
                    "That time has passed. Which new day should we try?",
                    "Die tijd is voorbij. Welke dag nu?",
                    "Daardie tyd is verby. Watter dag nou?",
                )
                .into()
            } else {
                match calendar::check_time(scope, &s.day, &s.from, Some(&s.until), None, lang).await {
                    Ok((line, free)) => {
                        slot = Some(watch::Slot { free, ..s.clone() });
                        line
                    }
                    Err(_) => unavailable_calendar(lang).text,
                }
            };
            detail.push('\n');
            detail.push_str(&line);
            // The calendar round trip can outlast an edit to the household plan.
            latest = ledger::read(scope).await?;
            if !latest.state.cards.iter().any(|c| {
                c.rule.id == card.rule.id
                    && c.rule.status == Stage::Idea
                    && c.rule.name == card.rule.name
                    && c.task == card.task
            }) {
                return Ok(plain(EXPIRED));
            }
            ledger = &latest;
        }
        let d = Discussion {
            current: Some(buy(self.amount, card.rule.name.clone())),
            saved: Some(card.rule.id),
            slot,
            language: lang,
            ..Default::default()
        };
        let mut answer = render(scope, ledger, id, d, "").await?;
        answer.text = format!(
            "{detail}\n{} · {}",
            lang.pick("Today", "Vandaag", "Vandag"),
            answer.text
        );
        Ok(answer)
    }
}

fn subject(d: &Discussion) -> Option<(&str, Option<i64>)> {
    match d.current.as_ref()? {
        Inquiry::Buy { name, amount, .. } => Some((name, Some(*amount))),
        Inquiry::Fact(Entry::Idea { name, .. }) => Some((name, None)),
        current => trip(current).map(|rule| (rule.name.as_str(), rule.target)),
    }
}

async fn decision(scope: &Scope, card: &Card, lang: Language) -> Result<String> {
    let id = card.rule.id;
    let approved = card.rule.status != Stage::Idea
        && db::query!(
            "SELECT CASE WHEN d.approver_a<>d.approver_b AND r.monthly={card.rule.monthly} THEN 1 ELSE 0 END
        FROM goal_rates r LEFT JOIN decisions d ON d.chat_id=r.chat_id AND d.proposal_id=r.proposal_id
        WHERE r.chat_id={scope.chat_id} AND r.goal_id={id} ORDER BY r.period DESC LIMIT 1"
        )
        .scalar::<i64>()
        .await?
            == Some(1);
    let mut line = if approved {
        lang.pick(
            "Both approved the funding plan.",
            "Jullie hebben de planning allebei goedgekeurd.",
            "Julle het albei die plan goedgekeur.",
        )
        .to_owned()
    } else if card.rule.status == Stage::Idea {
        lang.pick(
            "It’s a saved idea with nothing set aside.",
            "Het is een bewaard idee, zonder reservering.",
            "Dit is ’n gestoorde idee met niks opsy gesit nie.",
        )
        .into()
    } else {
        lang.pick("It’s on the board.", "Het staat op het bord.", "Dit is op die bord.")
            .into()
    };
    if card.rule.status == Stage::Paused {
        line.push_str(lang.pick(" Funding is paused.", " Sparen is gepauzeerd.", " Spaar is onderbreek."));
    }
    if card.actual > 0 {
        let saved = lang.amount(card.actual);
        line.push_str(&say!(
            lang,
            " {saved} in confirmed contributions.",
            " {saved} bevestigd gespaard.",
            " {saved} in bevestigde bydraes."
        ));
    }
    if card.paid > 0 {
        let paid = lang.amount(card.paid);
        line.push_str(&say!(lang, " {paid} paid.", " {paid} betaald.", " {paid} betaal."));
    }
    Ok(line)
}

pub(super) async fn preview(
    scope: &Scope,
    id: i64,
    line: &Line,
    d: &Discussion,
    request: &Help,
) -> Result<Option<Answer>> {
    if !line.clear || !line.prices.is_empty() {
        return Ok(None);
    }
    let lang = d.language;
    if let Some(Inquiry::Fact(Entry::Idea { name, .. })) = &d.current
        && line.has(&[
            "open for now",
            "leave the date",
            "leave the price",
            "no dates",
            "no cost",
            "no price",
            "without a date",
            "without dates",
            "nog geen",
            "open laten",
            "oop laat",
            "no date yet",
        ])
    {
        let mut answer = idea(name.clone(), lang).await?;
        answer.text = say!(
            lang,
            "We can leave dates and cost open. Save {name} as an idea for later?",
            "Datum en prijs mogen open blijven. {name} als idee bewaren?",
            "Datum en prys kan oop bly. Stoor {name} as ’n idee vir later?"
        );
        return Ok(Some(answer));
    }
    let recheck = line.has(&[
        "what changed",
        "what's changed",
        "what has changed",
        "still afford",
        "does it still fit",
        "check again",
        "wat is veranderd",
        "wat het verander",
        "wat verander",
    ]);
    if !recheck
        && !line.has(&[
            "agree to",
            "agree on",
            "agreed",
            "did we decide",
            "did we save",
            "is it saved",
            "saved on",
            "did we pay",
            "did we buy",
            "actually buy",
            "did we approve",
            "did we land",
            "are we with",
            "is it on the board",
            "what's the status",
            "just an idea",
            "afgesproken",
            "bewaard",
            "goedgekeurd",
            "afgespreek",
            "gestoor",
            "goedgekeur",
        ])
        && !matches!(request, Help::Status { name: _ })
    {
        return Ok(None);
    }
    let l = ledger::read(scope).await?;
    if recheck && let Some(basket) = d.basket.clone() {
        return together(&l, id, basket, lang, false).map(Some);
    }
    let mut cards = l
        .state
        .cards
        .iter()
        .filter(|c| intake::locate(&line.text, &c.rule.name.to_lowercase()).is_some());
    let card = cards.next();
    let choose = || {
        plain(lang.pick(
            "Which idea do you mean?",
            "Welk idee bedoel je?",
            "Watter idee bedoel jy?",
        ))
    };
    if cards.next().is_some() {
        return Ok(Some(choose()));
    }
    let prior = subject(d).filter(|(name, _)| {
        intake::locate(&line.text, &name.to_lowercase()).is_some()
            || line.has(&[
                " it ",
                " it?",
                " that ",
                "we land",
                "we decide",
                "what changed",
                "dit ",
                "het ",
                "daarmee",
                "daaroor",
            ])
            || line.text.ends_with(" it")
    });
    let requested = if let Help::Status { name: Some(name) } = request {
        Some(name.as_str()).filter(|s| name_ok(s) && intake::locate(&line.text, &s.to_lowercase()).is_some())
    } else {
        None
    };
    let recent = l
        .expenses
        .iter()
        .find(|e| intake::locate(&line.text, &e.name.to_lowercase()).is_some());
    let Some(name) = card
        .map(|c| c.rule.name.as_str())
        .or(requested)
        .or_else(|| recent.map(|e| e.name.as_str()))
        .or_else(|| prior.map(|(n, _)| n))
    else {
        if recheck && d.projection.is_some() {
            return Ok(None);
        }
        return Ok(Some(choose()));
    };
    let card = card.or_else(|| l.state.cards.iter().find(|c| c.rule.name.eq_ignore_ascii_case(name)));
    if let Some(record) = l.expenses.iter().find(|e| e.name.eq_ignore_ascii_case(name)) {
        let cost = lang.amount(record.amount - record.refunded);
        let date = &record.date;
        return Ok(Some(
            plain(say!(
                lang,
                "{name} · {cost} logged on {date}, after refunds.",
                "{name} · {cost} geboekt op {date}, na terugbetalingen.",
                "{name} · {cost} aangeteken op {date}, ná terugbetalings."
            ))
            .row(vec![link(
                lang.pick("Open Money", "Geld bekijken", "Sien Geld"),
                "#money",
            )]),
        ));
    }
    let mut reply = if let Some(card) = card {
        let quote = if l.demo { None } else { Quote::read(scope, card).await? };
        if let Some(q) = &quote
            && recheck
        {
            return q.recheck(scope, &l, card, id, lang).await.map(Some);
        }
        let amount = quote
            .as_ref()
            .map(|q| format!(" · {}", lang.amount(q.amount)))
            .unwrap_or_default();
        let status = decision(scope, card, lang).await?;
        plain(format!("{name}{amount} · {status}")).row(vec![link(
            lang.pick("Open goal", "Bekijk doel", "Sien doelwit"),
            &format!("#goal-{}", card.rule.id),
        )])
    } else if let Some((previous, amount)) = prior.filter(|(n, _)| n.eq_ignore_ascii_case(name)) {
        if recheck
            && let Some(Inquiry::Buy { reservation: None, .. }) = &d.current
            && d.slot.is_none()
        {
            let buy = Discussion {
                current: d.current.clone(),
                language: lang,
                ..Default::default()
            };
            return render(scope, &l, id, buy, "").await.map(Some);
        }
        let price = amount.map(|n| format!(" · {}", lang.amount(n))).unwrap_or_default();
        plain(say!(
            lang,
            "We only checked {previous}{price}. I can’t find a saved plan or recent payment for it.",
            "We hebben {previous}{price} alleen bekeken. Ik zie geen bewaard plan of recente betaling.",
            "Ons het net {previous}{price} nagegaan. Ek sien geen gestoorde plan of onlangse betaling nie."
        ))
    } else {
        return Ok(Some(choose()));
    };
    if !l.demo {
        let board = board::view(scope).await?;
        if let Some(review) = board["reviews"].as_array().and_then(|list| {
            list.iter().find(|r| {
                r["edit"]["rule"]["name"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(name))
            })
        }) {
            let votes = &review["votes"];
            reply.text.push_str(&say!(
                lang,
                " A change is under review · {votes}/2 approvals.",
                " Aanpassing in beoordeling · {votes}/2 goedkeuringen.",
                " Verandering ter insae · {votes}/2 goedkeurings."
            ));
        }
    }
    Ok(Some(reply))
}
