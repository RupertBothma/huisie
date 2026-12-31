use super::*;
use crate::config::services::Telegram;
use laravel::Result;
use turn::{Button, DraftRef, Part, Purpose, ReplySpec};

pub(super) fn expected(state: &Snapshot, goal: i64) -> Option<i64> {
    let p = state.profile.as_ref()?;
    if p.next_pay.as_deref() != Some(&state.today) || p.check_time.is_none() {
        return None;
    }
    let card = state
        .cards
        .iter()
        .find(|c| c.rule.id == goal && c.rule.status == Stage::Active && c.confirmed.is_none())?;
    let amount = planned(state, card);
    (amount > 0).then_some(amount)
}

pub(super) fn planned(state: &Snapshot, card: &Card) -> i64 {
    if let Some(after) = card.rule.after
        && !state
            .cards
            .iter()
            .any(|c| c.rule.id == after && c.rule.target.is_some_and(|t| c.actual >= t))
    {
        return 0;
    }
    let plan = card
        .overrides
        .get(&state.today[..7])
        .copied()
        .unwrap_or(card.rule.monthly);
    let prior = card.actual - card.confirmed.unwrap_or_default();
    card.rule.target.map_or(plan, |t| plan.min((t - prior).max(0)))
}

pub(super) async fn enabled(scope: &Scope) -> Result<bool> {
    let time = amsterdam_now()?.strftime("%H:%M").to_string();
    Ok(("07:00".."22:00").contains(&time.as_str()) &&
        db::query!("SELECT 1 FROM household WHERE chat_id={scope.chat_id} AND access_epoch={scope.access_epoch} AND opt_in_a AND opt_in_b")
        .scalar::<i64>().await?.is_some())
}

pub(in crate::household) async fn queue(tg: &Telegram, epoch: i64, now: i64) -> Result<()> {
    let local = super::super::calendar::local(now)?;
    let day = local.date().to_string();
    let time = local.strftime("%H:%M").to_string();
    let mut scope = Scope {
        chat_id: tg.chat_id,
        actor_id: tg.a,
        access_epoch: epoch,
        update_id: 0,
        inbox_attempt: None,
    };
    let key = format!("payday:{day}");
    if db::query!(
        "SELECT 1 FROM financial_profiles f JOIN household h ON h.chat_id=f.chat_id
        WHERE f.chat_id={tg.chat_id} AND h.opt_in_a AND h.opt_in_b AND json_extract(profile,'$.next_pay')={day}
        AND json_extract(profile,'$.check_time')<={time} AND NOT EXISTS (
            SELECT 1 FROM board_requests WHERE chat_id=f.chat_id AND actor_id={tg.a} AND request_id={key})"
    )
    .scalar::<i64>()
    .await?
    .is_none()
    {
        return Ok(());
    }
    db::transaction(async |_| {
        if !scope.is_current().await? || !enabled(&scope).await? {
            return Ok(());
        }
        let state = ledger::read(&scope).await?.state;
        let pending: Vec<_> = state
            .cards
            .iter()
            .filter_map(|c| expected(&state, c.rule.id).map(|amount| (c.rule.id, amount)))
            .take(5)
            .collect();
        if pending.is_empty() || !board::source(&mut scope, &key).await? {
            return Ok(());
        }
        let mut targets = vec![];
        for (index, (goal, amount)) in pending.into_iter().enumerate() {
            let prompt = chat::Inquiry::Payday {
                day: day.clone(),
                goal,
                amount,
            };
            let target = turn::draft(&scope, index as i64, Purpose::Planning, &prompt)
                .await?
                .ok_or_else(unavailable)?;
            targets.push(target);
        }
        let spec = ReplySpec::new(vec![Part::Planning(chat::Reply::Payday(targets))])?;
        super::super::worker::queue(&scope, &key, &[spec]).await
    })
    .await
}

pub(super) async fn message(
    scope: &Scope,
    targets: &[DraftRef],
    permitted: [i64; 2],
    buttons: &mut Vec<Button>,
) -> Result<Option<String>> {
    if !enabled(scope).await? {
        return Ok(None);
    }
    let state = ledger::read(scope).await?.state;
    let mut lines = vec![];
    for &target in targets {
        let Some(chat::Inquiry::Payday { day, goal, amount }) = chat::get(scope, target).await? else {
            continue;
        };
        if day != state.today || expected(&state, goal) != Some(amount) {
            continue;
        }
        let Some(card) = state.cards.iter().find(|c| c.rule.id == goal) else {
            continue;
        };
        let number = lines.len() + 1;
        lines.push(format!("{number}. {} · {}", card.rule.name, euros(amount)));
        for (action, label) in [
            (chat::Action::Save, format!("{number} · Yes, {}", euros(amount))),
            (chat::Action::Skip, format!("{number} · Skipped")),
        ] {
            buttons.push(Button {
                target,
                label,
                action: turn::Action::Planning(action),
                permitted,
            });
        }
    }
    if lines.is_empty() {
        return Ok(None);
    }
    let url = laravel::url::to("/plan");
    Ok(Some(format!(
        "Payday · What did you actually set aside?\n{}\nFor a different amount, reply with the goal and amount. Check in later or see all goals on {url}#paydays. Silence leaves deposits unconfirmed.",
        lines.join("\n")
    )))
}
