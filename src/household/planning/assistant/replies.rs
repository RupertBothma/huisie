use super::*;

pub(super) fn which_dates() -> Answer {
    plain("Which dates should I check? You can say a day or a week.")
        .calendar()
        .row(vec![button("This week", "week"), button("Next week", "next_week")])
}

pub(super) fn chat_reply(topic: intake::conversation::Topic, voice: bool) -> Answer {
    use intake::conversation::Topic;
    match topic {
        Topic::Test if voice => {
            plain("Loud and clear! Your voice note came through. Try asking “What’s on this week?”")
        }
        Topic::Test => plain("I’m here! Your message came through."),
        Topic::Greeting => plain("Hi! What’s on your mind?"),
        Topic::Thanks => plain("You’re welcome!"),
        Topic::WhichDates => which_dates(),
        Topic::CalendarChange => {
            plain("I can check the calendar here, but I can’t change it. Which day should I check?")
        }
        Topic::Help => plain(
            "You can ask me things like “What’s on this weekend?” or “Can we spend €80 on dinner?” I can also show how a new goal affects the others.",
        ),
    }
}

pub(super) fn menu() -> Answer {
    let config = laravel::config();
    let username = config
        .section::<crate::config::services::Huisie>()
        .telegram
        .as_ref()
        .and_then(|tg| tg.username.as_deref())
        .unwrap_or("Huisie");
    plain(if super::super::super::playground::enabled() {
        "I can check a price, look up dates or help you plan a goal. The demo calendar is read-only. What would you like to try?".to_owned()
    } else {
        format!("What are we planning together?\n\nChat as usual. I’ll wait for a pause and help when I can check a price, a plan or the calendar. Either of you can follow up. For a direct answer, mention @{username} or use a button.\n\nBoth of you see replies. OpenAI can read group messages and photos. Deepgram transcribes voice notes. Confirm spending and funding on the board.")
    })
        .row(vec![button("Check purchase","check"),button("New idea","idea")])
        .row(vec![button("Plan a trip","trip"),button("Calendar","calendar")])
        .row(vec![button("Goals","goals"),button("Finances","finances")])
        .row(vec![button("Things to decide","decide"),link("Open Huisie","")])
}

pub(super) fn prompt(action: &str) -> Result<Answer> {
    let (text, prompt, current) = match action {
        "idea" => (
            "What should we call the idea? Reply with a short name.",
            Prompt::Idea,
            None,
        ),
        "check" => (
            "What’s the price? Reply with an amount like €49,95, a voice note or a screenshot.",
            Prompt::Purchase("Purchase".into()),
            None,
        ),
        _ => (
            "What’s the total trip price? Reply with a quote, a screenshot or the amount in euros.",
            Prompt::Total,
            Some(Inquiry::Trip {
                rule: Rule {
                    name: "Holiday".into(),
                    status: Stage::Active,
                    fixed: true,
                    ..Default::default()
                },
                cushion: None,
            }),
        ),
    };
    plain(text).remember(Discussion {
        current,
        prompt,
        ..Default::default()
    })
}

pub(super) async fn idea(name: String, amount: Option<i64>) -> Result<Answer> {
    if !name_ok(&name) {
        return prompt("idea");
    }
    if demo::active().await? {
        return clarify(
            Discussion::default(),
            Prompt::Purchase(name.clone()),
            &format!("What price should we try for {name}?"),
            vec![],
        );
    }
    let task = amount
        .filter(|v| price(*v))
        .map(|v| format!("Check the price of {}", euros(v)));
    let entry = Entry::Idea {
        name: name.clone(),
        task,
        trip: None,
    };
    plain(format!(
        "{name} · Save this to Ideas for both of you? No money will be allocated."
    ))
    .row(vec![button("Save idea", "save"), button("Rename", "idea")])
    .remember(Discussion {
        current: Some(Inquiry::Fact(entry)),
        ..Default::default()
    })
}

pub(super) fn clarify(mut d: Discussion, prompt: Prompt, text: &str, choices: Vec<i64>) -> Result<Answer> {
    d.prompt = prompt;
    d.choices = choices.into_iter().filter(|v| price(*v)).take(2).collect();
    let buttons = d
        .choices
        .iter()
        .enumerate()
        .map(|(i, v)| button(&euros(*v), &format!("amount{i}")))
        .collect();
    plain(format!("One detail needed · {text}"))
        .row(buttons)
        .row(vec![button("Start over", "menu")])
        .remember(d)
}

pub(super) async fn overview(scope: &Scope, l: &ledger::Ledger, finances: bool) -> Result<Answer> {
    let state = &l.state;
    let names = scope.names().await?;
    if finances {
        let mut lines = vec![format!("This month · {} & {}", names.a, names.b)];
        if let Some(left) = state.available() {
            lines.push(if left >= 0 {
                format!("{} left for personal spending.", euros(left))
            } else {
                format!("{} over the spending limit.", euros(left))
            });
            lines.push(format!(
                "{} spent · {} reserved.",
                euros(state.spent),
                euros(state.held)
            ));
        }
        let plan = forecast::baseline(state).map_err(|_| unavailable())?;
        if (l.demo || crate::household::playground::enabled())
            && let (Some(p), Some(pay), Some(low)) = (&state.profile, plan.schedule.first(), plan.low)
        {
            let income = p.income + p.incomes.iter().map(|i| i.amount).sum::<i64>();
            let bills = p.bills.iter().map(|b| b.amount).sum::<i64>();
            lines.push(format!(
                "\n{} net income each month\n{} bills · {} regular spending, including the personal allowance",
                euros(income),
                euros(bills),
                euros(p.essentials)
            ));
            lines.push(format!(
                "{} for goals · {} cushion",
                euros(pay.amounts.values().sum()),
                euros(pay.free)
            ));
            lines.push(format!(
                "\nLowest balance · {} on {}\n{} above the cash minimum.",
                euros(low),
                plan.low_date,
                euros(low - p.floor)
            ));
        }
        if let Some(issue) = plan.missing.or(plan.blocked).or(plan.warning) {
            lines.push(issue);
        }
        if let Some(row) = plan.schedule.first() {
            lines.push(format!("Next payday · {}", row.date));
        }
        return Ok(plain(lines.join("\n")).row(vec![button("Check purchase", "check"), link("Open Money", "#money")]));
    }
    let text = chat::overview(l, &laravel::url::to("/plan"), &names).unwrap_or_else(|e| e);
    Ok(plain(text)
        .row(vec![button("New idea", "idea"), button("Things to decide", "decide")])
        .row(vec![link("Open goals", "")]))
}

pub(super) async fn decisions(scope: &Scope) -> Result<Answer> {
    let board = board::view(scope).await?;
    let reviews = board["reviews"].as_array().ok_or_else(unavailable)?;
    let options = board["options"].as_array().ok_or_else(unavailable)?;
    let mut reply = plain(if reviews.is_empty() {
        "No open reviews. Saved options are still ideas.".into()
    } else {
        format!(
            "{} open for review. Each of you signs in to approve the same version.",
            reviews.len()
        )
    });
    for review in reviews.iter().take(3) {
        let title = review["title"].as_str().ok_or_else(unavailable)?;
        let target = format!("#review-{}-{}", review["id"], review["version"]);
        reply = reply.row(vec![link(&format!("{} / 2 · {title}", review["votes"]), &target)]);
    }
    for option in options.iter().filter(|o| o["edit"]["kind"] == "holiday").take(3) {
        let rule = &option["edit"]["rule"];
        let name = rule["name"].as_str().ok_or_else(unavailable)?;
        let label = option["label"].as_str().ok_or_else(unavailable)?;
        reply = reply.row(vec![button(
            &format!("Resume {name} · {label}"),
            &format!("resume{}", option["id"]),
        )]);
    }
    Ok(reply.row(vec![link("All decisions", "#decisions"), button("Menu", "menu")]))
}

fn purchase(l: &ledger::Ledger, id: i64, name: &str, amount: i64, why: bool, d: &mut Discussion) -> Answer {
    let p = match l.purchase(amount, None) {
        Ok(p) => p,
        Err(e) => return plain(e),
    };
    let title = format!("{name} · {}", euros(amount));
    let mut lines = match p.fits {
        Some(true) => vec![p.message, title],
        Some(false) => vec![format!("Doesn’t fit · {title}"), p.message],
        None => vec![format!("One detail needed · {title}"), p.message],
    };
    if let Some(left) = p.left.filter(|n| *n >= 0 || p.headroom.is_some_and(|room| room < 0)) {
        lines.push(if left >= 0 {
            format!("{} left this month after this purchase.", euros(left))
        } else {
            format!("{} over the monthly limit.", euros(left))
        });
    }
    if why {
        if let Some(value) = p.headroom {
            let side = if value < 0 { "below" } else { "above" };
            lines.push(format!("{} {side} the minimum on {}.", euros(value), p.low_date));
        }
        if let Some(max) = p.maximum {
            lines.push(format!("Maximum today · {}.", euros(max)));
        }
    }
    lines.push("Nothing spent or reserved.".into());
    let mut prices = vec![button("Try another price", "price")];
    if let Some(max) = p.maximum.filter(|v| *v > 0 && *v < amount) {
        d.choices = vec![max];
        prices.push(button(&format!("Try {}", euros(max)), "amount0"));
    }
    let mut reply = plain(lines.join("\n")).row(prices);
    if p.fits.is_none() {
        reply = reply.row(vec![link("Check finances", "#money")]);
    }
    if l.demo {
        return reply.row(vec![button("Show why", "why"), link("Open Money", "#money")]);
    }
    reply
        .row(vec![button("Show why", "why"), button("Save idea", "save")])
        .row(vec![link("I bought it", &format!("#purchase-{id}"))])
}

fn missing(rule: &Rule) -> Option<(Prompt, &'static str)> {
    if rule.deposit.is_none() && rule.deposit_by.is_some() {
        Some((Prompt::Deposit, "How much is the deposit in euros?"))
    } else if rule.deposit.is_some() && rule.deposit_by.is_none() {
        Some((
            Prompt::DepositBy,
            "When is the deposit due? Reply with the date (YYYY-MM-DD).",
        ))
    } else if rule.deadline.is_none() {
        Some((
            Prompt::Deadline,
            "When is the final payment due? Reply with the date (YYYY-MM-DD).",
        ))
    } else if rule.target.is_none() {
        Some((Prompt::Total, "What’s the total price for everyone in euros?"))
    } else if rule.travel_start.is_none() && rule.travel_end.is_some() {
        Some((
            Prompt::Start,
            "When does the trip start? Reply with the date (YYYY-MM-DD).",
        ))
    } else if rule.travel_end.is_none() && rule.travel_start.is_some() {
        Some((Prompt::End, "When does the trip end? Reply with the date (YYYY-MM-DD)."))
    } else {
        None
    }
}

async fn calendar_check(scope: &Scope, rule: &Rule) -> Option<calendar::TravelCheck> {
    calendar::travel_check(scope, rule.travel_start.as_ref()?, rule.travel_end.as_ref()?)
        .await
        .ok()
}

fn calendar_range(first: &str, last: &str) -> String {
    let (Ok(a), Ok(b)) = (day(first), day(last)) else {
        return format!("{first} to {last}");
    };
    if a == b {
        return a.strftime("%-d %b %Y").to_string();
    }
    let from = if a.year() != b.year() {
        "%-d %b %Y"
    } else if a.month() != b.month() {
        "%-d %b"
    } else {
        "%-d"
    };
    format!("{}–{}", a.strftime(from), b.strftime("%-d %b %Y"))
}

fn summary(trial: &forecast::Comparison, rule: &Rule, check: Option<&calendar::TravelCheck>) -> String {
    let after = &trial.after;
    let due = rule.deadline.as_deref().unwrap_or("unknown");
    let date = |s: &str| {
        day(s).map_or_else(
            |_| s.to_string(),
            |d| {
                d.strftime(if s.get(..4) == due.get(..4) {
                    "%-d %b"
                } else {
                    "%-d %b %Y"
                })
                .to_string()
            },
        )
    };
    let mut lines = vec![format!(
        "{} · {} by {}",
        rule.name,
        timeline::amount(rule.target.unwrap_or_default()),
        calendar_range(due, due)
    )];
    if let Some(issue) = &after.missing {
        lines.push(format!("One detail needed · {issue}"));
    } else if let Some(issue) = &after.blocked {
        lines.push(format!("Doesn’t fit · {issue}"));
    } else if let Some(issue) = &after.warning {
        lines.push(issue.clone());
    }
    if let (Some(amount), Some(due)) = (rule.deposit, &rule.deposit_by) {
        lines.push(format!("Includes {} by {}", timeline::amount(amount), date(due)));
    }
    if let (Some(first), Some(last)) = (&rule.travel_start, &rule.travel_end) {
        let travel = calendar_range(first, last);
        lines.push(match check {
            Some(info) if let Some(clash) = &info.clash => {
                let other = match &info.alternative {
                    Some((a, b)) => format!(
                        "{} looks clear. Recheck the price and payment terms.",
                        calendar_range(a, b)
                    ),
                    None => "The next two weeks also clash.".into(),
                };
                format!("{travel} · Busy on {}\n{other}", date(clash))
            }
            Some(_) => format!("{travel} · No clash found"),
            None => format!("{travel} · Calendar unavailable"),
        });
    } else {
        lines.push("Travel dates not checked.".into());
    }
    if let Some(payday) = after.schedule.first() {
        let next = after.goal(rule.id).map_or(0, |g| g.next);
        let cushion = if payday.free < payday.cushion {
            format!("{} short of cushion", timeline::amount(payday.cushion - payday.free))
        } else if let Some(old) = trial
            .before
            .schedule
            .first()
            .filter(|old| old.cushion != payday.cushion)
        {
            format!(
                "cushion {} → {}",
                timeline::amount(old.cushion),
                timeline::amount(payday.cushion)
            )
        } else {
            format!("{} cushion", timeline::amount(payday.cushion))
        };
        lines.push(format!("Next pay · {} for trip · {cushion}", timeline::amount(next)));
    }
    for card in &trial.cards {
        if card.rule.id == rule.id {
            continue;
        }
        if let (Some(before), Some(now)) = (trial.before.goal(card.rule.id), after.goal(card.rule.id))
            && before.funded != now.funded
        {
            lines.push(format!(
                "{} · {} → {}",
                card.rule.name,
                date(before.funded.as_deref().unwrap_or("beyond forecast")),
                date(now.funded.as_deref().unwrap_or("beyond forecast"))
            ));
        }
    }
    lines.join("\n")
}

fn with_timeline(mut reply: Answer, trial: &forecast::Comparison, edit: &Edit, id: i64, demo: bool) -> Answer {
    if !trial.after.schedule.is_empty() && !trial.after.goals.is_empty() && trial.after.missing.is_none() {
        reply.chart = timeline::chart(trial, edit, demo, None);
        let open = link("Explore timeline", &format!("#timeline-{id}"));
        if let Some(row) = reply
            .buttons
            .first_mut()
            .filter(|row| row.len() == 1 && row[0]["callback_data"] == "h:amount0")
        {
            row.insert(0, open);
        } else {
            reply.buttons.insert(0, vec![open]);
        }
    }
    reply
}

pub(super) async fn render(
    scope: &Scope,
    l: &ledger::Ledger,
    id: i64,
    mut d: Discussion,
    view: &str,
) -> Result<Answer> {
    let Some(current) = d.current.take() else {
        return Ok(menu());
    };
    d.prompt = Prompt::None;
    d.choices.clear();
    d.alternative = None;
    d.revision = l.revision.clone();
    let mut reply = match &current {
        Inquiry::Buy {
            name,
            amount,
            reservation: None,
        } => purchase(l, id, name, *amount, view == "why", &mut d),
        Inquiry::Trip { rule, cushion } | Inquiry::Compare(Edit::Holiday { rule, cushion })
            if missing(rule).is_some() =>
        {
            let (prompt, ask) = missing(rule).ok_or_else(unavailable)?;
            let mut lines = vec![format!("One detail needed · {}", rule.name)];
            if let Some(total) = rule.target {
                lines.push(format!("{} total.", euros(total)));
            } else if prompt == Prompt::Total
                && let Ok(Some(limit)) = forecast::holiday_ceiling(&l.state, rule, *cushion)
            {
                lines.push(format!(
                    "Up to {} by the payment date to keep our goal dates.",
                    euros(limit)
                ));
            }
            if let Some(check) = calendar_check(scope, rule).await {
                lines.push(check.text);
            }
            lines.push(ask.into());
            d.prompt = prompt;
            plain(lines.join("\n"))
        }
        Inquiry::Compare(edit @ Edit::Holiday { rule, .. }) => {
            let trial = match l.trial(edit) {
                Ok(item) => item,
                Err(issue) => {
                    d.current = Some(current);
                    return plain(format!("One detail needed · {issue} Reply with corrected terms."))
                        .row(vec![button("Plan a trip", "trip")])
                        .remember(d);
                }
            };
            let check = calendar_check(scope, rule).await;
            let text = if view == "why" {
                let mut details = chat::comparison_text(&trial, edit);
                if let Some(info) = &check {
                    details.push('\n');
                    details.push_str(&info.text);
                }
                details
            } else {
                summary(&trial, rule, check.as_ref())
            };
            d.alternative = check.and_then(|c| c.alternative);
            let mut buttons = vec![];
            if let Some(amount) = trial.suggested_price.filter(|n| price(*n)) {
                d.choices.push(amount);
                buttons.push(button(&format!("Try {}", euros(amount)), "amount0"));
            }
            if rule.travel_start.is_none() {
                buttons.push(button("Check travel dates", "start_date"));
            }
            if d.alternative.is_some() {
                buttons.push(button("Find better dates", "dates"));
            }
            let mut reply = plain(text)
                .row(buttons)
                .row(vec![button("Try another price", "price"), button("Show why", "why")]);
            if let Some(Inquiry::Compare(first @ Edit::Holiday { rule: old, .. })) = &d.earlier {
                let previous = old.target.unwrap_or_default();
                let delta = rule.target.unwrap_or_default() - previous;
                let difference = match delta.cmp(&0) {
                    std::cmp::Ordering::Greater => format!("{} more", timeline::amount(delta)),
                    std::cmp::Ordering::Less => format!("{} less", timeline::amount(-delta)),
                    _ => "Same price".into(),
                };
                if view == "compare" {
                    let before = if let Ok(t) = l.trial(first) {
                        let old_check = calendar_check(scope, old).await;
                        let summary = summary(&t, old, old_check.as_ref());
                        if old.id == rule.id && old.name == rule.name {
                            let pair = forecast::Comparison {
                                before: t.after,
                                ..trial.clone()
                            };
                            reply.chart = timeline::chart(&pair, edit, l.demo, Some(previous));
                            reply = reply.row(vec![link("Explore option B", &format!("#timeline-{id}"))]);
                        }
                        summary
                    } else {
                        "These terms are out of date.".into()
                    };
                    reply.text = format!(
                        "A · {before}\n\nB · {}\n\nB · {difference}. Both use today’s plan.",
                        reply.text
                    );
                } else {
                    if delta != 0 && view != "why" {
                        reply
                            .text
                            .push_str(&format!("\n{difference} than {}", timeline::amount(previous)));
                        if let Ok(t) = l.trial(first)
                            && let (Some(a), Some(b)) = (t.after.goal(old.id), trial.after.goal(rule.id))
                            && a.next != b.next
                            && trial.after.missing.is_none()
                        {
                            let sign = if b.next > a.next { "+" } else { "" };
                            reply
                                .text
                                .push_str(&format!(" · {sign}{} next pay", timeline::amount(b.next - a.next)));
                        }
                    }
                    reply = reply.row(vec![button("Compare both options", "compare")]);
                }
            }
            if trial.after.missing.is_some() {
                reply = reply.row(vec![link("Check finances", "#money")]);
            } else if !matches!(view, "why" | "compare") {
                reply = with_timeline(reply, &trial, edit, id, l.demo);
            }
            if let Some(saved) = d.saved {
                reply.row(vec![link("Review together", &format!("#option-{saved}"))])
            } else {
                reply.text.push_str("\nNothing booked or funded.");
                if l.demo {
                    reply
                } else {
                    reply.row(vec![button("Save to board", "save")])
                }
            }
        }
        Inquiry::Compare(edit) => match l.trial(edit) {
            Ok(trial) => with_timeline(plain(chat::comparison_text(&trial, edit)), &trial, edit, id, l.demo),
            Err(message) => plain(message),
        },
        _ => return Ok(plain(BOARD)),
    };
    if view == "photo" {
        reply.text = format!("From the screenshot · Check the total and dates.\n{}", reply.text);
    }
    if view == "dates" {
        reply
            .text
            .push_str("\nUsing the same payment terms. Confirm the new quote.");
    }
    if reply.text.encode_utf16().count() > 3900 {
        reply.text = format!(
            "{}…\nOpen the board for all goals.",
            reply.text.chars().take(1850).collect::<String>()
        );
    }
    d.current = Some(current);
    reply.remember(d)
}
