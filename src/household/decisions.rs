use super::{
    Scope, amsterdam_now,
    budget::{self, Balance},
    domain_now, goals,
    intake::euros,
    memory, planning, telegram,
    turn::{self, Button, DraftRef, Part, Purpose, ReplySpec},
    wall_now,
    worker::queue,
};
use laravel::{Result, db};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Hold,
    Limit,
    Allocation(goals::Funding),
    Household(Box<planning::Edit>),
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Explicit,
    Suggested,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Change {
    pub kind: Kind,
    pub period: String,
    pub purpose: String,
    pub amount: i64,
    pub origin: Origin,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Impact {
    pub revision: i64,
    pub limit: Option<i64>,
    pub spent: i64,
    pub outstanding: i64,
    pub before: Option<i64>,
    pub after: Option<i64>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum Figures {
    Groceries(Impact),
    Savings(goals::Impact),
    Household(planning::Impact),
}

#[derive(Debug, db::FromRow)]
pub struct Preview {
    pub proposal_id: i64,
    pub version: i64,
    #[db(json)]
    pub details: Change,
    #[db(json)]
    pub impact: Figures,
    pub status: String,
    pub expires_at: i64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Approve,
    EditAmount,
    Decline,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Preview { target: DraftRef },
    Pending { target: DraftRef },
    Edit { target: DraftRef },
    Applied { target: DraftRef, revision: i64 },
    Declined { target: DraftRef },
    Record { proposal_id: i64 },
    Invalid,
}

#[derive(Debug, PartialEq, Eq)]
pub enum VoteResult {
    Ignored,
    Pending,
    Refreshed,
    Editing,
    Declined,
    Applied,
}

fn unavailable() -> laravel::Error {
    laravel::Error::msg("Shared proposal unavailable")
}

fn current_period() -> Result<String> {
    Ok(amsterdam_now()?.strftime("%Y-%m").to_string())
}

impl Change {
    fn ends(&self) -> &str {
        match &self.kind {
            Kind::Allocation(change) => &change.through,
            _ => &self.period,
        }
    }

    fn editable(&self) -> bool {
        !matches!(self.kind, Kind::Household(_)) && !matches!(&self.kind,Kind::Allocation(change) if !change.editable())
    }

    fn valid(&self) -> Result<bool> {
        Ok((self.amount > 0 || matches!(self.kind, Kind::Household(_)))
            && super::intake::valid_date(&format!("{}-01", self.period))
            && self.period >= current_period()?
            && self.ends() >= self.period.as_str()
            && super::intake::valid_date(&format!("{}-01", self.ends()))
            && match self.kind {
                Kind::Allocation(_) | Kind::Household(_) => {
                    !self.purpose.trim().is_empty()
                        && !self.purpose.contains(char::is_control)
                        && self.purpose.encode_utf16().count() <= 220
                }
                _ => budget::merchant(Some(self.purpose.clone())).is_some(),
            })
    }

    async fn current_impact(&self, scope: &Scope) -> Result<Figures> {
        match &self.kind {
            Kind::Household(edit) => Ok(Figures::Household(Box::pin(edit.impact(scope)).await?)),
            Kind::Allocation(funding) => Ok(Figures::Savings(funding.impact(scope, self).await?)),
            _ => Ok(Figures::Groceries(
                self.simulate(&budget::snapshot(scope, &self.period).await?)?,
            )),
        }
    }

    pub fn simulate(&self, balance: &Balance) -> Result<Impact> {
        if self.amount <= 0 || self.period != balance.period || balance.category != "groceries" {
            return Err(unavailable());
        }
        // An unrepresentable shortfall blocks this proposal, never the purchase that prompted a refresh.
        let after = match self.kind {
            Kind::Allocation(_) | Kind::Household(_) => return Err(unavailable()),
            Kind::Hold => balance.available.and_then(|free| free.checked_sub(self.amount)),
            Kind::Limit => self
                .amount
                .checked_sub(balance.spent)
                .and_then(|left| left.checked_sub(balance.outstanding)),
        };
        Ok(Impact {
            revision: balance.revision,
            limit: balance.limit,
            spent: balance.spent,
            outstanding: balance.outstanding,
            before: balance.available,
            after,
        })
    }

    fn reason(&self, figures: &Figures) -> Result<String> {
        let amount = euros(self.amount);
        let detail = match self.kind {
            Kind::Household(_) => {
                let Figures::Household(plan) = figures else {
                    return Err(unavailable());
                };
                return Ok(format!("Approved by Partner A and Partner B.\n{}", plan.message));
            }
            Kind::Allocation(_) => {
                let Figures::Savings(impact) = figures else {
                    return Err(unavailable());
                };
                return Ok(format!(
                    "Approved by Partner A and Partner B.\n{}",
                    impact.describe(self, None)?
                ));
            }
            Kind::Hold => format!("You both approved {amount} for {}.", self.purpose),
            Kind::Limit => format!("You both approved a {amount} grocery limit for {}.", self.purpose),
        };
        let origin = match self.origin {
            Origin::Explicit => "One of you proposed that amount.",
            Origin::Suggested => "I suggested that amount.",
        };
        Ok(format!(
            "{detail} {origin}\n{} groceries · Approved by Partner A and Partner B.",
            budget::month(&self.period)?
        ))
    }
}

impl Preview {
    fn target(&self) -> DraftRef {
        DraftRef {
            id: self.proposal_id,
            version: self.version,
        }
    }

    fn allowed(&self) -> bool {
        match &self.impact {
            Figures::Household(plan) => plan.allowed,
            Figures::Savings(impact) => impact.blocked.is_none(),
            Figures::Groceries(impact) => {
                impact.after.is_some_and(|left| left >= 0)
                    && !(self.details.kind == Kind::Limit && impact.limit == Some(self.details.amount))
            }
        }
    }

    fn reply(&self) -> Result<ReplySpec> {
        reply(Reply::Preview { target: self.target() })
    }
}

fn reply(item: Reply) -> Result<ReplySpec> {
    ReplySpec::new(vec![Part::Decision(item)])
}

pub async fn propose(scope: &Scope, change: Change) -> Result<Preview> {
    if scope.inbox_attempt.is_none() || !change.valid()? || telegram::verify_group().await? != Some(scope.access_epoch)
    {
        return Err(unavailable());
    }
    db::transaction(async |_| {
        let target = turn::draft(scope, 0, Purpose::Decision, &())
            .await?
            .ok_or_else(unavailable)?;
        let preview = create(scope, target, change).await?;
        queue(
            scope,
            &format!("proposal:{}:{}", target.id, target.version),
            &[preview.reply()?],
        )
        .await?;
        Ok(preview)
    })
    .await
}

// The intake transaction has already verified the household and reserved a slot for this request.
pub(super) async fn open(scope: &Scope, target: DraftRef, change: Change) -> Result<ReplySpec> {
    if !change.valid()? {
        return reply(Reply::Invalid);
    }
    create(scope, target, change).await?.reply()
}

async fn create(scope: &Scope, target: DraftRef, change: Change) -> Result<Preview> {
    if let Kind::Household(edit) = &change.kind {
        use laravel::time::ToSpan;
        let today = amsterdam_now()?.date();
        let tomorrow = today.checked_add(1.days())?.to_string();
        if edit.expires_today(&today.to_string()) || tomorrow[..7] != change.period {
            let expiry =
                super::calendar::instant(&tomorrow, "00:00").ok_or_else(unavailable)? - domain_now() + wall_now();
            db::query!("UPDATE drafts SET expires_at=min(expires_at,{expiry}) WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}")
                .update().await?;
        }
    }
    let impact = change.current_impact(scope).await?;
    let details = serde_json::to_string(&change)?;
    let figures = serde_json::to_string(&impact)?;
    let now = wall_now();
    db::query!(
        "INSERT INTO proposals(chat_id,proposal_id,version,access_epoch,source_update_id,details,impact,status,created_at,expires_at)
         SELECT chat_id,id,version,access_epoch,coalesce(amount_update_id,update_id),{details},{figures},'open',{now},expires_at
         FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
            AND access_epoch={scope.access_epoch} AND purpose='decision' AND status='pending' AND expires_at>{now}
         ON CONFLICT(chat_id,proposal_id,version) DO NOTHING"
    )
    .insert()
    .await?;
    let preview = load(scope, target)
        .await?
        .filter(|p| p.details == change && p.status == "open")
        .ok_or_else(unavailable)?;
    db::query!("UPDATE drafts SET payload=NULL WHERE chat_id={scope.chat_id} AND id={target.id}")
        .update()
        .await?;
    Ok(preview)
}

async fn load(scope: &Scope, target: DraftRef) -> Result<Option<Preview>> {
    db::query!(
        "SELECT p.* FROM proposals p JOIN drafts d ON d.chat_id=p.chat_id AND d.id=p.proposal_id AND d.version=p.version
         WHERE p.chat_id={scope.chat_id} AND p.proposal_id={target.id} AND p.version={target.version}
            AND p.access_epoch={scope.access_epoch} AND d.access_epoch=p.access_epoch AND d.purpose='decision'"
    )
    .select_one_as()
    .await
}

pub(super) async fn revise(scope: &Scope, target: DraftRef, change: Change) -> Result<Option<ReplySpec>> {
    let Some(p) = load(scope, target).await? else {
        return Ok(None);
    };
    if p.status != "open"
        || p.expires_at <= wall_now()
        || !matches!(p.impact, Figures::Household(_))
        || !matches!(change.kind, Kind::Household(_))
        || !change.valid()?
    {
        return Ok(None);
    }
    db::query!("UPDATE drafts SET amount_update_id={scope.update_id} WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}")
        .update().await?;
    replace(scope, target, change).await.map(Some)
}

// A balance is a dated observation. Reusing the old cash figure after another entry
// would silently absorb that entry into a snapshot that never included it.
async fn refresh_one(scope: &Scope, preview: Preview) -> Result<ReplySpec> {
    let target = preview.target();
    if let Kind::Household(edit) = &preview.details.kind
        && matches!(**edit, planning::Edit::Setup { .. })
    {
        set_status(scope, target, "superseded").await?;
        return ReplySpec::new(vec![turn::Part::Planning(planning::chat::Reply::Details(
            "The household figures changed. I closed the old snapshot. Please confirm the current balance on /board before agreeing to new limits.".into()
        ))]);
    }
    replace(scope, target, preview.details).await
}

pub(super) async fn expire(chat_id: i64, now: i64) -> Result<()> {
    let month = current_period()?;
    db::query!(
        "UPDATE proposals SET status='expired' WHERE chat_id={chat_id}
        AND status IN ('open','editing') AND (expires_at<={now} OR coalesce(json_extract(details,'$.kind.allocation.through'),period)<{month})"
    )
    .update()
    .await?;
    Ok(())
}

pub async fn approve(scope: &Scope, proposal_id: i64, version: i64) -> Result<VoteResult> {
    if scope.inbox_attempt.is_none() || telegram::verify_group().await? != Some(scope.access_epoch) {
        return Err(unavailable());
    }
    callback(
        scope,
        DraftRef {
            id: proposal_id,
            version,
        },
        Action::Approve,
    )
    .await
}

pub(super) async fn callback(scope: &Scope, target: DraftRef, action: Action) -> Result<VoteResult> {
    db::transaction_with_attempts(3, async |tx| {
        // Take write ownership before comparing the lease, the keyboard and the ledger.
        let Some(preview) = db::query!(
            tx,
            "UPDATE proposals SET status=status WHERE chat_id={scope.chat_id} AND proposal_id={target.id}
             AND version={target.version} AND access_epoch={scope.access_epoch} AND status='open'
             AND EXISTS (SELECT 1 FROM drafts WHERE chat_id={scope.chat_id} AND id={target.id}
                AND version={target.version} AND access_epoch={scope.access_epoch} AND purpose='decision'
                AND status='pending') RETURNING *"
        )
        .update_returning_as::<Preview>()
        .await?
        else {
            return Ok(VoteResult::Ignored);
        };
        if turn::leased_callback(scope, None).await? != Some((target, turn::Action::Decision(action))) {
            return Ok(VoteResult::Ignored);
        }
        decide(scope, target, action, preview).await
    })
    .await
}

// The signed-in web request has already taken the household write lock.
pub(super) async fn board_vote(scope: &Scope, target: DraftRef, approve: bool) -> Result<VoteResult> {
    if !scope.is_current().await?
        || db::query!(
            "SELECT inbox_id FROM board_requests
        WHERE chat_id={scope.chat_id} AND actor_id={scope.actor_id} AND inbox_id={scope.update_id}"
        )
        .scalar::<i64>()
        .await?
        .is_none()
    {
        return Ok(VoteResult::Ignored);
    }
    let Some(preview) = load(scope, target)
        .await?
        .filter(|p| p.status == "open" && matches!(p.impact, Figures::Household(_)))
    else {
        return Ok(VoteResult::Ignored);
    };
    decide(
        scope,
        target,
        if approve { Action::Approve } else { Action::Decline },
        preview,
    )
    .await
}

async fn decide(scope: &Scope, target: DraftRef, action: Action, preview: Preview) -> Result<VoteResult> {
    if preview.expires_at <= wall_now() || preview.details.ends() < current_period()?.as_str() {
        set_status(scope, target, "expired").await?;
        return Ok(VoteResult::Ignored);
    }
    let (result, replies) = match action {
        Action::Decline => {
            set_status(scope, target, "declined").await?;
            (VoteResult::Declined, vec![reply(Reply::Declined { target })?])
        }
        Action::EditAmount if !preview.details.editable() => return Ok(VoteResult::Ignored),
        Action::EditAmount => {
            set_status(scope, target, "editing").await?;
            (VoteResult::Editing, vec![reply(Reply::Edit { target })?])
        }
        Action::Approve => vote(scope, preview).await?,
    };
    queue(scope, &format!("decision:{}", scope.update_id), &replies).await?;
    Ok(result)
}

async fn vote(scope: &Scope, preview: Preview) -> Result<(VoteResult, Vec<ReplySpec>)> {
    let target = preview.target();
    if preview.details.current_impact(scope).await? != preview.impact {
        let updated = refresh_one(scope, preview).await?;
        return Ok((VoteResult::Refreshed, vec![updated]));
    }
    if !preview.allowed() {
        return Ok((VoteResult::Ignored, vec![]));
    }
    let now = domain_now();
    let inserted = db::query!(
        "INSERT INTO votes(chat_id,proposal_id,version,actor_id,update_id,voted_at)
         VALUES({scope.chat_id},{target.id},{target.version},{scope.actor_id},{scope.update_id},{now})
         ON CONFLICT(chat_id,proposal_id,version,actor_id) DO NOTHING RETURNING actor_id"
    )
    .insert_returning()
    .await?;
    if inserted.is_none() {
        return Ok((VoteResult::Pending, vec![]));
    }
    let votes = db::query!(
        "SELECT count(*) FROM votes WHERE chat_id={scope.chat_id}
            AND proposal_id={target.id} AND version={target.version}"
    )
    .scalar::<i64>()
    .await?;
    if votes == Some(1) {
        return Ok((VoteResult::Pending, vec![reply(Reply::Pending { target })?]));
    }
    if votes != Some(2) {
        return Err(unavailable());
    }
    let change = preview.details;
    set_status(scope, target, "applied").await?;
    let mut replies = vec![reply(Reply::Applied { target, revision: 0 })?];
    match &preview.impact {
        Figures::Household(plan) => {
            let Kind::Household(edit) = &change.kind else {
                return Err(unavailable());
            };
            Box::pin(edit.apply(scope, target.id, plan)).await?;
            replies.extend(refresh_goals(scope).await?);
        }
        Figures::Savings(impact) => {
            impact.apply(scope, target, &change).await?;
            replies.extend(refresh_goals(scope).await?);
        }
        Figures::Groceries(_) => replies.extend(apply(scope, target, &change).await?),
    }
    let [a, b] = replies[0].recipients;
    db::query!(
        "INSERT INTO decisions(chat_id,proposal_id,version,approver_a,approver_b,applied_at)
         VALUES({scope.chat_id},{target.id},{target.version},{a},{b},{now})"
    )
    .insert()
    .await?;
    memory::index_decision(scope, target, &change.reason(&preview.impact)?).await?;
    Ok((VoteResult::Applied, replies))
}

async fn apply(scope: &Scope, target: DraftRef, change: &Change) -> Result<Vec<ReplySpec>> {
    let period = &change.period;
    budget::advance(scope, period).await?;
    match change.kind {
        Kind::Allocation(_) | Kind::Household(_) => return Err(unavailable()),
        Kind::Hold => {
            db::query!(
                "INSERT INTO reservations(chat_id,period,category,amount,purpose,decision_id)
                 VALUES({scope.chat_id},{period},'groceries',{change.amount},{change.purpose},{target.id})"
            )
            .insert()
            .await?;
        }
        Kind::Limit => {
            db::query!(
                "UPDATE budgets SET limit_cents={change.amount}
                WHERE chat_id={scope.chat_id} AND period={period} AND category='groceries'"
            )
            .update()
            .await?;
        }
    }
    refresh(scope, &budget::snapshot(scope, period).await?).await
}

async fn set_status(scope: &Scope, target: DraftRef, status: &str) -> Result<()> {
    db::query!(
        "UPDATE proposals SET status={status} WHERE chat_id={scope.chat_id}
        AND proposal_id={target.id} AND version={target.version}"
    )
    .update()
    .await?;
    db::query!(
        "UPDATE drafts SET reply_message_id=NULL,
        status=CASE WHEN {status}='editing' THEN 'pending' ELSE {status} END
        WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}"
    )
    .update()
    .await?;
    Ok(())
}

async fn replace(scope: &Scope, target: DraftRef, mut change: Change) -> Result<ReplySpec> {
    if matches!(change.kind, Kind::Allocation(_)) {
        change.period = change.period.max(current_period()?);
    }
    db::query!(
        "UPDATE proposals SET status='superseded' WHERE chat_id={scope.chat_id}
        AND proposal_id={target.id} AND version={target.version} AND status IN ('open','editing')"
    )
    .update()
    .await?;
    let row = db::query!(
        "UPDATE drafts SET version=version+1,reply_message_id=NULL
        WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
           AND purpose='decision' AND access_epoch={scope.access_epoch} AND status='pending'
        RETURNING version"
    )
    .update_returning()
    .await?
    .ok_or_else(unavailable)?;
    let next = DraftRef {
        id: target.id,
        version: row.try_get("version")?,
    };
    create(scope, next, change).await?.reply()
}

pub(super) async fn refresh(scope: &Scope, balance: &Balance) -> Result<Vec<ReplySpec>> {
    let now = wall_now();
    let proposals = db::query!(
        "SELECT * FROM proposals WHERE chat_id={scope.chat_id} AND period={balance.period}
        AND json_extract(details,'$.kind') IN ('hold','limit')
        AND access_epoch={scope.access_epoch} AND status='open' AND expires_at>{now} ORDER BY proposal_id"
    )
    .select_as::<Preview>()
    .await?;
    let mut replies = vec![];
    let month = current_period()?;
    for p in proposals {
        if p.details.period >= month && Figures::Groceries(p.details.simulate(balance)?) != p.impact {
            replies.push(refresh_one(scope, p).await?);
        }
    }
    replies.extend(Box::pin(refresh_plans(scope)).await?);
    Ok(replies)
}

pub(super) async fn refresh_plans(scope: &Scope) -> Result<Vec<ReplySpec>> {
    let now = wall_now();
    let month = current_period()?;
    let proposals = db::query!(
        "SELECT * FROM proposals WHERE chat_id={scope.chat_id} AND access_epoch={scope.access_epoch}
        AND status='open' AND expires_at>{now} AND period>={month}
        AND json_type(details,'$.kind.household')='object' ORDER BY proposal_id"
    )
    .select_as::<Preview>()
    .await?;
    let mut replies = vec![];
    for p in proposals {
        if p.details.current_impact(scope).await? != p.impact {
            replies.push(refresh_one(scope, p).await?);
        }
    }
    Ok(replies)
}

pub(super) async fn refresh_goals(scope: &Scope) -> Result<Vec<ReplySpec>> {
    let now = wall_now();
    let month = current_period()?;
    let proposals = db::query!(
        "SELECT * FROM proposals WHERE chat_id={scope.chat_id} AND access_epoch={scope.access_epoch}
          AND status='open' AND expires_at>{now} AND json_extract(details,'$.kind.allocation.through')>={month}
          ORDER BY proposal_id"
    )
    .select_as::<Preview>()
    .await?;
    let mut replies = vec![];
    for p in proposals {
        if p.details.current_impact(scope).await? != p.impact {
            replies.push(refresh_one(scope, p).await?);
        }
    }
    replies.extend(Box::pin(refresh_plans(scope)).await?);
    Ok(replies)
}

// A later category clarification or ledger refresh must still cite the message supplying the price.
pub(super) async fn amount_source(scope: &Scope, target: DraftRef, source: i64) -> Result<()> {
    if scope.inbox_attempt.is_none() {
        return Err(unavailable());
    }
    let changed = db::query!(
        "UPDATE drafts SET amount_update_id={source}
        WHERE chat_id={scope.chat_id} AND id={target.id} AND version={target.version}
          AND access_epoch={scope.access_epoch} AND status='pending' AND purpose IN ('intake','decision')
          AND EXISTS (SELECT 1 FROM inbox WHERE chat_id={scope.chat_id} AND id={source} AND access_epoch={scope.access_epoch})"
    )
    .update()
    .await?;
    if changed != 1 {
        return Err(unavailable());
    }
    Ok(())
}

pub(super) async fn edit(scope: &Scope, target: DraftRef, amount: Option<i64>) -> Result<()> {
    db::transaction(async |_| {
        if !scope.is_current().await? {
            return Ok(());
        }
        let Some(mut preview) = load(scope, target).await? else {
            return Ok(());
        };
        if !preview.details.editable()
            || preview.status != "editing"
            || preview.expires_at <= wall_now()
            || preview.details.ends() < current_period()?.as_str()
        {
            return Ok(());
        }
        let next = if let Some(cents) = amount {
            amount_source(scope, target, scope.update_id).await?;
            preview.details.amount = cents;
            preview.details.origin = Origin::Explicit;
            replace(scope, target, preview.details).await?
        } else {
            reply(Reply::Edit { target })?
        };
        queue(scope, &format!("decision-edit:{}", scope.update_id), &[next]).await
    })
    .await
}

async fn record(scope: &Scope, id: i64) -> Result<Option<String>> {
    let Some(row) = db::query!(
        "SELECT x.version,x.applied_at,n.wording,p.impact FROM decisions x
         JOIN proposals p ON p.chat_id=x.chat_id AND p.proposal_id=x.proposal_id AND p.version=x.version
         JOIN notes n ON n.chat_id=x.chat_id AND n.approved_decision_id=x.proposal_id
         WHERE x.chat_id={scope.chat_id} AND x.proposal_id={id} AND p.status='applied'"
    )
    .select_one()
    .await?
    else {
        return Ok(None);
    };
    let date = laravel::time::Timestamp::from_second(row.try_get("applied_at")?)?.in_tz("Europe/Amsterdam")?;
    let mut text = format!(
        "Shared decision #{id} · version {} · {} Amsterdam\n{}",
        row.try_get::<i64>("version")?,
        date.strftime("%-d %B %Y at %H:%M"),
        scope.names().await?.decision(&row.try_get::<String>("wording")?)
    );
    let Figures::Groceries(impact) = serde_json::from_str(&row.try_get::<String>("impact")?)? else {
        return Ok(Some(text));
    };
    let before = match impact.before {
        Some(n) if n < 0 => format!("{} shortfall", euros(n)),
        Some(n) => euros(n),
        None => "No limit".into(),
    };
    text.push_str(&format!(
        "\nAvailable before · {before}\nAvailable after · {}",
        euros(impact.after.ok_or_else(unavailable)?)
    ));
    Ok(Some(text))
}

pub(super) async fn resolve(
    scope: &Scope,
    item: &mut Reply,
    buttons: &mut Vec<Button>,
    permitted: [i64; 2],
) -> Result<Option<String>> {
    let target = match *item {
        Reply::Preview { target }
        | Reply::Pending { target }
        | Reply::Applied { target, .. }
        | Reply::Declined { target }
        | Reply::Edit { target } => target,
        Reply::Record { proposal_id } => return record(scope, proposal_id).await,
        Reply::Invalid => {
            return Ok(Some(
                "Please give a short purpose and the current or a future grocery month.".into(),
            ));
        }
    };
    // A committed notice survives reverification by the same two partners. No controls cross epochs.
    let preview = if matches!(item, Reply::Applied { .. }) {
        let [a, b] = permitted;
        db::query!(
            "SELECT p.* FROM decisions x JOIN proposals p
            ON p.chat_id=x.chat_id AND p.proposal_id=x.proposal_id AND p.version=x.version
            WHERE x.chat_id={scope.chat_id} AND x.proposal_id={target.id} AND x.version={target.version}
              AND x.approver_a={a} AND x.approver_b={b} AND p.status='applied'"
        )
        .select_one_as()
        .await?
    } else {
        load(scope, target).await?
    };
    let Some(preview) = preview else {
        return Ok(None);
    };
    let names = scope.names().await?;
    let change = &preview.details;
    let impact = &preview.impact;
    let month = budget::month(&change.period)?;
    match item {
        Reply::Applied { revision, .. } if preview.status == "applied" => {
            if let Figures::Household(plan) = impact {
                return Ok(Some(format!(
                    "Agreed by both partners. No payment or booking was made.\n{}",
                    plan.telegram(&names)
                )));
            }
            if let Figures::Savings(savings) = impact {
                return Ok(Some(format!(
                    "Applied · {}\nNo actual deposit was recorded.",
                    savings.describe(change, Some(&names))?
                )));
            }
            let balance = budget::snapshot(scope, &change.period).await?;
            *revision = balance.revision;
            let amount = euros(change.amount);
            let detail = match change.kind {
                Kind::Allocation(_) | Kind::Household(_) => return Err(unavailable()),
                Kind::Hold => format!("Reserved {amount} for {}", change.purpose),
                Kind::Limit => format!("Set the limit to {amount} · {}", change.purpose),
            };
            return Ok(Some(format!("Applied · {detail}\n{}", balance.describe()?)));
        }
        Reply::Declined { .. } if preview.status == "declined" => {
            return Ok(Some(format!(
                "Declined · {} · {month}. Nothing changed.",
                change.purpose
            )));
        }
        _ if preview.expires_at <= wall_now() || change.ends() < current_period()?.as_str() => return Ok(None),
        Reply::Edit { .. } if preview.status == "editing" => {
            if matches!(change.kind, Kind::Allocation(_)) {
                return Ok(Some(format!(
                    "{} · {month}. Reply with the revised euro amount. Both approvals will be needed.",
                    change.purpose
                )));
            }
            return Ok(Some(format!(
                "{} · {month} groceries. Reply with one new euro amount. Both approvals will be needed.",
                change.purpose
            )));
        }
        Reply::Preview { .. } | Reply::Pending { .. } if preview.status == "open" => {}
        _ => return Ok(None),
    }
    let pending = matches!(item, Reply::Pending { .. });
    if !pending
        && db::query!(
            "SELECT 1 FROM buttons WHERE chat_id={scope.chat_id}
        AND draft_id={target.id} AND version={target.version} LIMIT 1"
        )
        .scalar::<i64>()
        .await?
        .is_some()
    {
        return Ok(None);
    }
    let stage = if pending {
        "1 of 2 approved. Use the original Approve button."
    } else if !preview.allowed() {
        "Cannot apply. Nothing changed."
    } else if target.version > 1 && db::query!(
        "SELECT 1 FROM proposals WHERE chat_id={scope.chat_id} AND proposal_id={target.id} AND version<{target.version} LIMIT 1"
    ).scalar::<i64>().await?.is_some() {
        "Awaiting approval · Updated. Both partners must approve again."
    } else {
        "Awaiting approval"
    };
    // A status update must never rebind the shared keyboard after the first vote.
    if !pending {
        let mut button = |action, label: &str| {
            buttons.push(Button {
                target,
                action: turn::Action::Decision(action),
                label: label.into(),
                permitted,
            })
        };
        if preview.allowed() && !matches!(impact,Figures::Household(plan) if plan.board_only) {
            button(Action::Approve, "Approve");
        }
        if change.editable() {
            button(Action::EditAmount, "Edit amount");
        }
        button(Action::Decline, "Decline");
    }
    let impact = match impact {
        Figures::Household(plan) => {
            let expires =
                super::calendar::local(preview.expires_at - wall_now() + domain_now())?.strftime("%Y-%m-%d %H:%M");
            let stage = if pending && plan.board_only {
                "1 of 2 approved. Open /board to review."
            } else {
                stage
            };
            return Ok(Some(format!(
                "{stage} · v{}\n{}\nExpires {expires} Amsterdam.\n{}#review-{}-{}",
                target.version,
                plan.telegram(&names),
                laravel::url::to("/plan"),
                target.id,
                target.version
            )));
        }
        Figures::Savings(savings) => return Ok(Some(format!("{stage}\n{}", savings.describe(change, Some(&names))?))),
        Figures::Groceries(impact) => impact,
    };
    let amount = euros(change.amount);
    let intent = match change.kind {
        Kind::Allocation(_) | Kind::Household(_) => return Err(unavailable()),
        Kind::Hold => format!("Reserve {amount} for {}", change.purpose),
        Kind::Limit => {
            let previous = impact.limit.map(euros).unwrap_or_else(|| "no limit".to_owned());
            format!("Set limit from {previous} to {amount} · {}", change.purpose)
        }
    };
    let before = match impact.before {
        Some(n) if n < 0 => format!("{} shortfall now", euros(n)),
        Some(n) => format!("{} available now", euros(n)),
        None => "No limit yet".to_owned(),
    };
    let after = match impact.after {
        None if change.kind == Kind::Hold && impact.before.is_none() => "Please set a limit together first.".to_owned(),
        None => "The shortfall exceeds the supported range.".to_owned(),
        Some(n) if n < 0 => format!("{} shortfall if approved", euros(n)),
        Some(_) if !preview.allowed() => "This limit is already in place.".to_owned(),
        Some(n) => format!("{} available after approval", euros(n)),
    };
    let origin = if change.origin == Origin::Suggested {
        " · Suggested by Huisie"
    } else {
        ""
    };
    Ok(Some(format!(
        "{stage}\n{month} groceries · {intent}{origin}\n{} spent · {} reserved\n{before} · {after}",
        euros(impact.spent),
        euros(impact.outstanding)
    )))
}
