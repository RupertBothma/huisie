pub mod support;

use app::household::{
    Scope,
    budget::read_budget,
    decisions::{self, Change, Kind, Origin, VoteResult},
    intake::{Intake, IntakeAgent},
    memory::find_notes,
    turn, wall_now,
};
use laravel::{ai::Agent, db, http::client, testing::prelude::*, time::Timestamp};
use serde_json::json;
use support::{ledger::*, *};

type Key = (i64, String);

async fn setup(app: &Application, http: &client::HttpFake) -> laravel::Result<Scope> {
    let s = seed(app).await?;
    buy(app, http, 4, 3860, false).await?;
    check(&s, "receipt_confirmed").await?;
    Ok(s)
}

async fn propose(app: &Application, id: i64, kind: &str, cents: i64) -> laravel::Result<()> {
    let value = format!("€{}.{:02}", cents / 100, cents % 100);
    let intent = serde_json::from_value::<Intake>(json!({"requests":[{(kind):{
        "purpose":if kind=="hold" {"Friday’s dinner"} else {"January groceries"},
        "category":"groceries","period":"2027-01","amount":cents,
        "checks":{"uncertain":[],"evidence":[{"field":"amount","text":value}]}
    }}]}))?;
    let _model = IntakeAgent::fake().reply(intent).prevent_stray_prompts();
    send(
        app,
        id,
        &format!("Propose a {kind} of {value} for Friday’s dinner in January groceries"),
        80,
    )
    .await;
    drain().await
}

async fn press(app: &Application, id: i64, actor: &str, key: &Key) -> laravel::Result<()> {
    post(app, tap(id, actor, key)).await;
    drain().await
}

async fn open_votes() -> laravel::Result<i64> {
    Ok(
        db::query!("SELECT count(*) FROM votes JOIN proposals USING(chat_id,proposal_id,version) WHERE status='open'")
            .scalar()
            .await?
            .unwrap(),
    )
}

fn text(http: &client::HttpFake) -> String {
    last(http)["text"].as_str().unwrap().to_owned()
}

#[laravel::test(app = household)]
async fn two_distinct_people(app: Application) -> laravel::Result<()> {
    let http = replies(100);
    let s = setup(&app, &http).await?;
    propose(&app, 6, "hold", 4500).await?;
    let approve = button(&http, "Approve").await?;
    let preview = text(&http);
    for expected in [
        "Awaiting approval",
        "Friday’s dinner",
        "January 2027",
        "€45",
        "€126",
        "€81",
    ] {
        assert!(preview.contains(expected), "{preview}");
    }
    assert_eq!(open_votes().await?, 0);
    for id in 7..=8 {
        press(&app, id, "a", &approve).await?;
    }
    assert!(text(&http).contains("1 of 2 approved"));
    let votes = open_votes().await?;
    let available = read_budget(&s, "2027-01").await?.available.unwrap();
    assert_eq!((votes, available), (1, 12600));
    assert!(find_notes(&s, &["dinner".into()]).await?.is_empty());
    press(&app, 9, "b", &approve).await?;
    let applied = text(&http);
    for expected in ["Applied", "€324 spent", "€45 reserved", "€81"] {
        assert!(applied.contains(expected), "{applied}");
    }
    assert_eq!(check(&s, "both_voted").await?.revision, 3);
    press(&app, 10, "b", &approve).await?;
    let decisions = find_notes(&s, &["dinner".into()]).await?;
    assert_eq!(decisions.len(), 1);
    assert!(decisions[0].approved_decision_id.is_some());
    let _model = IntakeAgent::fake()
        .reply(serde_json::from_value::<Intake>(json!({
            "requests":[{"why":{"terms":["45"],"checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€45"}]}}}]
        }))?)
        .prevent_stray_prompts();
    send(&app, 11, "Why did we set aside €45?", 80).await;
    drain().await?;
    let answer = text(&http);
    for expected in [
        "Approved decision",
        "2 January 2027",
        "Partner A",
        "Partner B",
        "€45",
        "Friday’s dinner",
        "January 2027",
    ] {
        assert!(answer.contains(expected), "{answer}");
    }
    assert!(!answer.contains("suggested"));
    assert!(!last(&http).to_string().contains("Correct"));
    assert!(!last(&http).to_string().contains("Forget"));
    let open = button(&http, "Open shared decision").await?;
    drop(_model);
    buy(&app, &http, 12, 1000, false).await?;
    press(&app, 14, "a", &open).await?;
    let record = text(&http);
    for expected in [
        "version 1",
        "Partner A",
        "Partner B",
        "€45",
        "Friday’s dinner",
        "2 January 2027",
        "€126",
        "€81",
    ] {
        assert!(record.contains(expected), "{record}");
    }
    assert!(last(&http)["reply_markup"].is_null());
    assert_eq!(read_budget(&s, "2027-01").await?.available, Some(7100));
    Ok(())
}

#[laravel::test(app = household)]
async fn ten_euros_between_votes(app: Application) -> laravel::Result<()> {
    let http = replies(100);
    let s = setup(&app, &http).await?;
    propose(&app, 6, "hold", 4500).await?;
    let old = button(&http, "Approve").await?;
    press(&app, 7, "a", &old).await?;
    buy(&app, &http, 8, 1000, false).await?;
    press(&app, 10, "b", &old).await?;
    let votes = open_votes().await?;
    let figures = db::query!(
        "SELECT json_extract(impact,'$.before') AS now,json_extract(impact,'$.after') AS after
                              FROM proposals WHERE status='open'"
    )
    .select_one()
    .await?
    .unwrap();
    let (now, after) = (figures.try_get::<i64>("now")?, figures.try_get::<i64>("after")?);
    assert_eq!((votes, now, after), (0, 11600, 7100));
    let preview = text(&http);
    assert!(
        preview.contains("€116") && preview.contains("€71") && preview.contains("Awaiting approval"),
        "{preview}"
    );
    let fresh = button(&http, "Approve").await?;
    assert_ne!(fresh, old);
    press(&app, 11, "b", &fresh).await?;
    press(&app, 12, "a", &old).await?;
    check(&s, "other_1000_before_b").await?;
    press(&app, 13, "a", &fresh).await?;
    check(&s, "two_fresh_votes").await?;
    Ok(())
}

async fn race_callback(update: i64) -> laravel::Result<()> {
    let _http = replies(200);
    let until = wall_now() + 60;
    let row = db::query!(
        "UPDATE inbox SET state='leased', attempts=1, lease_until={until}
        WHERE update_id={update} AND state='new' RETURNING id,payload"
    )
    .update_returning()
    .await?
    .unwrap();
    let mut s = scope("b", row.try_get("id")?, 1);
    s.inbox_attempt = Some(1);
    let input = serde_json::from_str(&row.try_get::<String>("payload")?)?;
    assert!(turn::handle(s, input).await?.is_empty());
    Ok(())
}

#[laravel::test]
async fn race_to_apply(_app: Application) -> laravel::Result<()> {
    let dir = private_dir();
    let url = format!("sqlite://{}/race.sqlite?mode=rwc", dir.path().display());
    let left = committed(&url);
    left.command("migrate").await.assert_successful();
    let s = left
        .scope(async || -> laravel::Result<_> {
            let http = replies(100);
            let s = setup(&left, &http).await?;
            propose(&left, 6, "hold", 4500).await?;
            let key = button(&http, "Approve").await?;
            press(&left, 7, "a", &key).await?;
            for id in [8, 9] {
                post(&left, tap(id, "b", &key)).await;
            }
            Ok(s)
        })
        .await?;
    let right = committed(&url);
    let now = cases()["seed"]["as_of"].as_str().unwrap().parse::<Timestamp>()?;
    right.travel_to(now);
    let (a, b) = tokio::join!(
        left.scope(async || race_callback(8).await),
        right.scope(async || race_callback(9).await)
    );
    a?;
    b?;
    drop((left, right));
    let reopened = committed(&url);
    reopened
        .scope(async || -> laravel::Result<()> {
            reopened.travel_to(now);
            let http = replies(200);
            db::query!("UPDATE inbox SET lease_until=0 WHERE state='leased'")
                .update()
                .await?;
            drain().await?;
            assert!(text(&http).contains("Applied"));
            let decisions = db::query!("SELECT count(*) FROM decisions")
                .scalar::<i64>()
                .await?
                .unwrap();
            let holds = db::query!("SELECT count(*) FROM reservations")
                .scalar::<i64>()
                .await?
                .unwrap();
            assert_eq!((decisions, holds), (1, 1));
            assert_eq!(check(&s, "both_voted").await?.revision, 3);
            assert_eq!(find_notes(&s, &["dinner".into()]).await?.len(), 1);
            Ok(())
        })
        .await
}

#[laravel::test(app = household)]
async fn editing_invalidates_old_approvals_and_question(app: Application) -> laravel::Result<()> {
    let http = replies(100);
    let s = setup(&app, &http).await?;
    propose(&app, 6, "hold", 4500).await?;
    let key = button(&http, "Approve").await?;
    let edit = button(&http, "Edit amount").await?;
    press(&app, 7, "a", &key).await?;
    press(&app, 8, "b", &edit).await?;
    let prompt = db::query!("SELECT provider_ref FROM effects ORDER BY id DESC LIMIT 1")
        .scalar()
        .await?
        .unwrap();
    voice_to_text_prompt(&app, &http, 9, prompt).await?;
    press(&app, 10, "b", &key).await?;
    check(&s, "only_a_voted").await?;
    send(&app, 11, "€40 or €50", prompt).await;
    drain().await?;
    assert!(text(&http).contains("amount"));
    send(&app, 12, "€40", prompt).await;
    drain().await?;
    let updated = text(&http);
    assert!(
        updated.contains("€40") && updated.contains("€86") && updated.contains("Awaiting approval"),
        "{updated}"
    );
    let fresh = button(&http, "Approve").await?;
    assert_eq!(open_votes().await?, 0);
    send(&app, 13, "€37", prompt).await;
    drain().await?;
    press(&app, 14, "b", &fresh).await?;
    press(&app, 15, "a", &key).await?;
    check(&s, "only_a_voted").await?;
    press(&app, 16, "a", &fresh).await?;
    assert_eq!(read_budget(&s, "2027-01").await?.available, Some(8600));
    Ok(())
}

#[laravel::test(app = household)]
async fn create_limit_then_change_by_one_cent(app: Application) -> laravel::Result<()> {
    let http = replies(100);
    let s = setup(&app, &http).await?;
    db::query!("UPDATE budgets SET limit_cents=NULL").update().await?;
    propose(&app, 6, "hold", 4500).await?;
    assert!(text(&http).to_lowercase().contains("limit"));
    assert!(!last(&http).to_string().contains("Approve"));
    propose(&app, 7, "limit", 45000).await?;
    let first = button(&http, "Approve").await?;
    assert!(text(&http).contains("€126"));
    press(&app, 8, "b", &first).await?;
    assert_eq!(read_budget(&s, "2027-01").await?.limit, None);
    press(&app, 9, "a", &first).await?;
    assert_eq!(read_budget(&s, "2027-01").await?.limit, Some(45000));
    propose(&app, 10, "limit", 45001).await?;
    let second = button(&http, "Approve").await?;
    let preview = text(&http);
    assert!(preview.contains("€450.01") && preview.contains("€126.01"), "{preview}");
    press(&app, 11, "a", &second).await?;
    assert_eq!(read_budget(&s, "2027-01").await?.limit, Some(45000));
    press(&app, 12, "b", &second).await?;
    let b = read_budget(&s, "2027-01").await?;
    assert_eq!((b.limit, b.available, b.revision), (Some(45001), Some(12601), 4));
    Ok(())
}

#[laravel::test(app = household)]
async fn shortfall_and_silence_cannot_reserve(app: Application) -> laravel::Result<()> {
    let http = replies(100);
    let s = setup(&app, &http).await?;
    propose(&app, 6, "hold", 12601).await?;
    let denied = text(&http);
    assert!(denied.contains("€0.01") && denied.contains("shortfall"), "{denied}");
    assert!(!last(&http).to_string().contains("Approve"));
    propose(&app, 7, "hold", 4500).await?;
    let approve = button(&http, "Approve").await?;
    let decline = button(&http, "Decline").await?;
    press(&app, 8, "a", &approve).await?;
    press(&app, 9, "b", &decline).await?;
    assert!(text(&http).contains("Declined"));
    press(&app, 10, "b", &approve).await?;
    assert_eq!(open_votes().await?, 0);
    check(&s, "receipt_confirmed").await?;
    assert_eq!(
        db::query!("SELECT count(*) FROM decisions").scalar::<i64>().await?,
        Some(0)
    );
    Ok(())
}

#[tokio::test]
async fn expiry_uses_elapsed_time_and_amsterdam_month_end() -> laravel::Result<()> {
    for (start, delta) in [("2027-01-02T12:00:00+01:00", 86400), ("2027-01-31T23:59:59+01:00", 1)] {
        let app = household();
        app.scope(async || -> laravel::Result<()> {
            let http = replies(100);
            let s = setup(&app, &http).await?;
            app.travel_to(start.parse::<Timestamp>()?);
            propose(&app, 6, "hold", 4500).await?;
            let key = button(&http, "Approve").await?;
            press(&app, 7, "a", &key).await?;
            app.travel(delta.seconds());
            drain().await?;
            assert_eq!(
                db::query!("SELECT status FROM proposals")
                    .scalar::<String>()
                    .await?
                    .as_deref(),
                Some("expired")
            );
            press(&app, 8, "b", &key).await?;
            check(&s, "receipt_confirmed").await?;
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[laravel::test(app = household)]
async fn decision_failure_rolls_back_second_vote_and_mutation(app: Application) -> laravel::Result<()> {
    let http = replies(100);
    let s = setup(&app, &http).await?;
    propose(&app, 6, "hold", 4500).await?;
    let key = button(&http, "Approve").await?;
    press(&app, 7, "a", &key).await?;
    db::query!(
        "CREATE TRIGGER stop_decision BEFORE INSERT ON decisions
                WHEN EXISTS (SELECT 1 FROM reservations)
                BEGIN SELECT RAISE(ABORT,'decision'); END"
    )
    .statement()
    .await?;
    press(&app, 8, "b", &key).await?;
    assert_eq!(open_votes().await?, 1);
    assert_eq!(check(&s, "receipt_confirmed").await?.revision, 2);
    assert_eq!(
        db::query!("SELECT count(*) FROM inbox WHERE failures=1")
            .scalar::<i64>()
            .await?,
        Some(1)
    );
    db::query!("DROP TRIGGER stop_decision").statement().await?;
    app.travel(2.seconds());
    drain().await?;
    assert_eq!(check(&s, "both_voted").await?.revision, 3);
    Ok(())
}

async fn claim(update: i64, actor: &str) -> laravel::Result<Scope> {
    let until = wall_now() + 60;
    let row = db::query!(
        "UPDATE inbox SET state='leased', attempts=1, lease_until={until}
        WHERE update_id={update} AND state='new' RETURNING id"
    )
    .update_returning()
    .await?
    .unwrap();
    let mut s = scope(actor, row.try_get("id")?, 1);
    s.inbox_attempt = Some(1);
    Ok(s)
}

#[laravel::test(app = household)]
async fn only_matching_leased_approve_can_vote_for_a_suggestion(app: Application) -> laravel::Result<()> {
    let http = replies(100);
    let s = setup(&app, &http).await?;
    send(&app, 6, "Show the suggested amount", 80).await;
    let proposal_scope = claim(6, "b").await?;
    let suggested = &cases()["seed"]["demo_offer"];
    let draft = decisions::propose(
        &proposal_scope,
        Change {
            kind: Kind::Hold,
            origin: Origin::Suggested,
            purpose: suggested["purpose"].as_str().unwrap().into(),
            period: suggested["period"].as_str().unwrap().into(),
            amount: suggested["cents"].as_i64().unwrap(),
        },
    )
    .await?;
    drain().await?;
    assert!(text(&http).contains("Suggested"));
    let approve = button(&http, "Approve").await?;
    let edit = button(&http, "Edit amount").await?;
    let target = turn::DraftRef {
        id: draft.proposal_id,
        version: draft.version,
    };
    let forged = turn::Action::Decision(decisions::Action::Approve);
    for choice in [forged, turn::Action::ConfirmExpense, turn::Action::Remember] {
        assert_eq!(
            turn::confirm_once(&s, target, choice, async || panic!("ordinary confirmation bypass")).await?,
            None
        );
    }
    assert!(decisions::approve(&s, target.id, target.version).await.is_err());
    assert_eq!(
        decisions::approve(&proposal_scope, target.id, target.version).await?,
        VoteResult::Ignored
    );
    post(&app, tap(7, "a", &edit)).await;
    let wrong = claim(7, "a").await?;
    assert_eq!(
        decisions::approve(&wrong, target.id, target.version).await?,
        VoteResult::Ignored
    );
    post(&app, tap(8, "a", &approve)).await;
    let a = claim(8, "a").await?;
    for bad in [
        Scope {
            actor_id: s.actor_id + 1,
            ..a
        },
        Scope {
            inbox_attempt: Some(2),
            ..a
        },
    ] {
        assert_eq!(
            decisions::approve(&bad, target.id, target.version).await?,
            VoteResult::Ignored
        );
    }
    assert_eq!(
        decisions::approve(&a, target.id, target.version + 1).await?,
        VoteResult::Ignored
    );
    assert_eq!(open_votes().await?, 0);
    assert_eq!(
        decisions::approve(&a, target.id, target.version).await?,
        VoteResult::Pending
    );
    press(&app, 9, "b", &approve).await?;
    let hits = find_notes(&s, &["dinner".into()]).await?;
    assert_eq!(hits.len(), 1);
    assert!(
        hits[0]
            .wording
            .contains(cases()["dinner"]["why"]["answer"].as_str().unwrap())
    );
    check(&s, "both_voted").await?;
    Ok(())
}

#[laravel::test(app = household)]
async fn recheck_under_the_write_lock_refreshes_even_without_a_published_change(
    app: Application,
) -> laravel::Result<()> {
    let http = replies(100);
    let s = setup(&app, &http).await?;
    propose(&app, 6, "hold", 4500).await?;
    let old = button(&http, "Approve").await?;
    press(&app, 7, "a", &old).await?;
    db::query!("UPDATE budgets SET limit_cents=36899,revision=revision+1")
        .update()
        .await?;
    press(&app, 8, "b", &old).await?;
    assert_eq!(open_votes().await?, 0);
    let revised = text(&http);
    assert!(
        revised.contains("€0.01 shortfall") && revised.contains("€44.99"),
        "{revised}"
    );
    assert!(!last(&http).to_string().contains("Approve"));
    assert_eq!(read_budget(&s, "2027-01").await?.outstanding, 0);
    assert_eq!(
        db::query!("SELECT count(*) FROM proposals").scalar::<i64>().await?,
        Some(2)
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn copied_preview_cannot_invalidate_the_shared_keyboard(app: Application) -> laravel::Result<()> {
    let http = replies(100);
    let s = setup(&app, &http).await?;
    propose(&app, 6, "hold", 4500).await?;
    let old = button(&http, "Approve").await?;
    let spec = db::query!("SELECT spec FROM effects WHERE provider_ref={old.0}")
        .scalar::<String>()
        .await?
        .unwrap();
    press(&app, 7, "a", &old).await?;
    app::household::worker::queue(&s, "copy", &[serde_json::from_str(&spec)?]).await?;
    drain().await?;
    press(&app, 8, "b", &old).await?;
    check(&s, "both_voted").await?;
    Ok(())
}

#[laravel::test(app = household)]
async fn why_matches_only_this_household_and_exact_amount(app: Application) -> laravel::Result<()> {
    let http = replies(100);
    let s = setup(&app, &http).await?;
    propose(&app, 6, "hold", 4501).await?;
    let key = button(&http, "Approve").await?;
    press(&app, 7, "a", &key).await?;
    press(&app, 8, "b", &key).await?;
    let other = cases()["actors"]["other_chat"].as_i64().unwrap();
    db::query!("INSERT INTO household(chat_id,partner_a,partner_b,bot_id) VALUES({other},-1,-2,-3)")
        .insert()
        .await?;
    db::query!(
        "INSERT INTO notes(chat_id,author,on_date,recorded_at,wording,labels,approved_decision_id)
        VALUES({s.chat_id},101,'2027-01-02',5,'fake €45 dinner','[]',NULL),
        ({other},-1,'2027-01-02',5,'foreign €45 dinner','[]',1)"
    )
    .insert()
    .await?;
    let ask = |term: &str| {
        serde_json::from_value::<Intake>(
            json!({"requests":[{"why":{"terms":[term],"checks":{"uncertain":[],"evidence":[]}}}]}),
        )
        .unwrap()
    };
    let _model = IntakeAgent::fake()
        .reply(ask("€45"))
        .reply(ask("dinner"))
        .prevent_stray_prompts();
    send(&app, 9, "Why did we reserve €45?", 80).await;
    drain().await?;
    assert!(!text(&http).contains("€45"));
    assert!(last(&http)["reply_markup"].is_null());
    send(&app, 10, "Why did we reserve money for dinner?", 80).await;
    drain().await?;
    let result = text(&http);
    assert!(
        result.contains("€45.01") && !result.contains("foreign") && !result.contains("fake"),
        "{result}"
    );
    Ok(())
}

#[laravel::test(app = household)]
async fn invalid_pending_amount_never_prevents_a_real_expense(app: Application) -> laravel::Result<()> {
    let http = replies(100);
    let s = setup(&app, &http).await?;
    propose(&app, 6, "hold", i64::MAX).await?;
    assert!(text(&http).contains("shortfall"));
    buy(&app, &http, 7, 13000, false).await?;
    check(&s, "other_13000_without_hold").await?;
    assert_eq!(open_votes().await?, 0);
    Ok(())
}

#[laravel::test(app = household)]
async fn version_fields_cannot_change_out_from_under_a_vote(app: Application) -> laravel::Result<()> {
    let http = replies(100);
    let s = setup(&app, &http).await?;
    propose(&app, 6, "hold", 4500).await?;
    let key = button(&http, "Approve").await?;
    press(&app, 7, "a", &key).await?;
    assert!(
        db::query!("UPDATE proposals SET details=json_set(details,'$.purpose','substitution') WHERE status='open'")
            .update()
            .await
            .is_err()
    );
    press(&app, 8, "b", &key).await?;
    check(&s, "both_voted").await?;
    assert_eq!(find_notes(&s, &["dinner".into()]).await?.len(), 1);
    Ok(())
}

#[laravel::test(app = household)]
async fn missing_amount_requires_evidence_and_scenarios_cannot_vote(app: Application) -> laravel::Result<()> {
    let http = replies(100);
    let s = setup(&app, &http).await?;
    let mut scenario = json!({"purpose":"Friday’s dinner","amount":4500,"checks":{"uncertain":[],"evidence":[]}});
    let hypothetical = serde_json::from_value::<Intake>(json!({"requests":[{"scenario":scenario}]}))?;
    scenario["category"] = json!("groceries");
    let invented = serde_json::from_value::<Intake>(json!({"requests":[{"hold":scenario}]}))?;
    let _model = IntakeAgent::fake()
        .reply(hypothetical)
        .reply(invented)
        .prevent_stray_prompts();
    send(&app, 6, "What if we reserve €45 for Friday’s dinner?", 80).await;
    drain().await?;
    assert!(last(&http)["reply_markup"].is_null());
    send(&app, 7, "Reserve some money for Friday’s dinner", 80).await;
    drain().await?;
    assert!(text(&http).contains("amount"));
    assert_eq!(
        db::query!("SELECT count(*) FROM proposals").scalar::<i64>().await?,
        Some(0)
    );
    let prompt = db::query!("SELECT provider_ref FROM effects ORDER BY id DESC LIMIT 1")
        .scalar()
        .await?
        .unwrap();
    send(&app, 8, "€41.99", prompt).await;
    drain().await?;
    let card = text(&http);
    assert!(card.contains("€41.99") && card.contains("€84.01"), "{card}");
    button(&http, "Approve").await?;
    assert_eq!(open_votes().await?, 0);
    check(&s, "only_a_voted").await?;
    Ok(())
}

#[laravel::test(app = household)]
async fn failed_outbox_rolls_back_the_search_index_too(app: Application) -> laravel::Result<()> {
    let http = replies(100);
    let s = setup(&app, &http).await?;
    propose(&app, 6, "hold", 4500).await?;
    let key = button(&http, "Approve").await?;
    press(&app, 7, "a", &key).await?;
    db::query!(
        "CREATE TRIGGER stop_application BEFORE INSERT ON effects
        WHEN EXISTS (SELECT 1 FROM notes WHERE approved_decision_id IS NOT NULL)
        BEGIN SELECT RAISE(ABORT,'outbox'); END"
    )
    .statement()
    .await?;
    press(&app, 8, "b", &key).await?;
    assert_eq!(open_votes().await?, 1);
    assert_eq!(
        db::query!("SELECT count(*) FROM decisions").scalar::<i64>().await?,
        Some(0)
    );
    assert!(find_notes(&s, &["dinner".into()]).await?.is_empty());
    assert_eq!(check(&s, "only_a_voted").await?.revision, 2);
    db::query!("DROP TRIGGER stop_application").statement().await?;
    app.travel(2.seconds());
    drain().await?;
    assert_eq!(check(&s, "both_voted").await?.revision, 3);
    assert_eq!(find_notes(&s, &["dinner".into()]).await?.len(), 1);
    Ok(())
}

#[laravel::test(app = household)]
async fn delayed_applied_notice_survives_two_new_proofs_without_reviving_old_keys(
    app: Application,
) -> laravel::Result<()> {
    use app::household::worker::work_once;
    let http = replies(100);
    let mut s = setup(&app, &http).await?;
    propose(&app, 6, "hold", 4500).await?;
    let key = button(&http, "Approve").await?;
    press(&app, 7, "a", &key).await?;
    post(&app, tap(8, "b", &key)).await;
    assert!(work_once().await?);
    check(&s, "both_voted").await?;
    drop(http);
    {
        let _limited = telegram().with(
            "*/sendMessage",
            client::response().status(429).json(json!({
                "ok":false,"error_code":429,"parameters":{"retry_after":20}
            })),
        );
        assert!(work_once().await?);
    }
    let http = replies(200);
    let mut join = message(9, "stranger", "");
    join["message"]["new_chat_members"] = json!([{"id":303}]);
    post(&app, join).await;
    post(&app, message(10, "a", "/start")).await;
    drain().await?;
    prove(&app, 11, "a", 200).await;
    app.travel(20.seconds());
    assert!(!work_once().await?);
    http.assert_not_sent(|request| request.data()["text"].as_str().is_some_and(|s| s.contains("Applied")));
    prove(&app, 12, "b", 200).await;
    drain().await?;
    let notice = text(&http);
    assert!(
        notice.contains("Applied") && notice.contains("€81") && notice.contains("Friday’s dinner"),
        "{notice}"
    );
    assert!(last(&http)["reply_markup"].is_null());
    press(&app, 13, "b", &key).await?;
    s.access_epoch = 2;
    check(&s, "both_voted").await?;
    assert_eq!(
        http.sent()
            .iter()
            .filter(|request| request.data()["text"].as_str().is_some_and(|s| s.contains("Applied")))
            .count(),
        1
    );
    Ok(())
}

async fn ask_why(
    app: &Application,
    http: &client::HttpFake,
    id: i64,
    terms: &[&str],
    evidence: Option<&str>,
    question: &str,
) -> laravel::Result<String> {
    let spans = evidence
        .map(|text| json!({"field":"amount","text":text}))
        .into_iter()
        .collect::<Vec<_>>();
    let intent = serde_json::from_value::<Intake>(json!({"requests":[{"why":{
        "terms":terms,"checks":{"uncertain":[],"evidence":spans}
    }}]}))?;
    let _model = IntakeAgent::fake().reply(intent).prevent_stray_prompts();
    send(app, id, question, 80).await;
    drain().await?;
    Ok(text(http))
}

async fn reserve_for(
    app: &Application,
    id: i64,
    actor: &str,
    source: i64,
    purpose: &str,
    checks: serde_json::Value,
) -> laravel::Result<()> {
    let request = serde_json::from_value::<Intake>(json!({"requests":[{"hold":{
        "purpose":purpose,"amount":4500,"category":"groceries","period":"2027-01","checks":checks
    }}]}))?;
    let _model = IntakeAgent::fake().reply(request).prevent_stray_prompts();
    let mut update = message(id, actor, &format!("Reserve €45 for {purpose}"));
    update["message"]["message_id"] = json!(source);
    update["message"]["reply_to_message"] = bot_message(80);
    post(app, update).await;
    drain().await
}

#[laravel::test(app = household)]
async fn why_requires_the_evidenced_price_even_when_only_the_purpose_is_a_term(
    app: Application,
) -> laravel::Result<()> {
    let http = replies(100);
    setup(&app, &http).await?;
    propose(&app, 6, "hold", 4501).await?;
    let key = button(&http, "Approve").await?;
    press(&app, 7, "a", &key).await?;
    press(&app, 8, "b", &key).await?;
    let question = "Why did we reserve €45 for dinner?";
    let answer = ask_why(&app, &http, 9, &["dinner"], Some("€45"), question).await?;
    assert!(
        !answer.contains("€45.01") && last(&http)["reply_markup"].is_null(),
        "{answer}"
    );
    let invalid = ask_why(&app, &http, 10, &["dinner"], Some("€45.01"), question).await?;
    assert!(
        !invalid.contains("€45.01") && last(&http)["reply_markup"].is_null(),
        "{invalid}"
    );
    let invalid_term = ask_why(&app, &http, 11, &["dinner", "€45.01"], None, question).await?;
    assert!(
        !invalid_term.contains("€45.01") && last(&http)["reply_markup"].is_null(),
        "{invalid_term}"
    );
    let valid = ask_why(
        &app,
        &http,
        12,
        &["dinner"],
        Some("€45.01"),
        "Why did we reserve €45.01 for dinner?",
    )
    .await?;
    assert!(valid.contains("€45.01") && valid.contains("Friday’s dinner"), "{valid}");
    let omitted = ask_why(&app, &http, 13, &["dinner"], None, question).await?;
    assert!(
        !omitted.contains("€45.01") && last(&http)["reply_markup"].is_null(),
        "{omitted}"
    );
    let copied = db::query!(
        "SELECT count(*) FROM effects WHERE instr(spec,{question})>0
                    OR instr(spec,'€45')>0 OR instr(spec,'dinner')>0"
    )
    .scalar::<i64>()
    .await?;
    assert_eq!(copied, Some(0));
    Ok(())
}

#[laravel::test(app = household)]
async fn why_requires_the_purpose_even_when_the_price_is_a_term(app: Application) -> laravel::Result<()> {
    let http = replies(100);
    setup(&app, &http).await?;
    reserve_for(
        &app,
        6,
        "b",
        100,
        "Sunday picnic",
        json!({"uncertain":[],"evidence":[]}),
    )
    .await?;
    let picnic = button(&http, "Approve").await?;
    press(&app, 7, "a", &picnic).await?;
    press(&app, 8, "b", &picnic).await?;
    let question = "Why did we reserve €45 for dinner?";
    let none = ask_why(&app, &http, 9, &["€45", "dinner"], None, question).await?;
    assert!(
        !none.contains("picnic") && last(&http)["reply_markup"].is_null(),
        "{none}"
    );
    propose(&app, 10, "hold", 4500).await?;
    let dinner = button(&http, "Approve").await?;
    press(&app, 11, "a", &dinner).await?;
    press(&app, 12, "b", &dinner).await?;
    let answer = ask_why(&app, &http, 13, &["€45", "dinner"], Some("€45"), question).await?;
    assert!(
        answer.contains("Friday’s dinner") && !answer.contains("picnic"),
        "{answer}"
    );
    button(&http, "Open shared decision").await?;
    Ok(())
}

#[laravel::test(app = household)]
async fn edited_amount_keeps_the_editors_source_after_balance_refresh(app: Application) -> laravel::Result<()> {
    let http = replies(200);
    let s = setup(&app, &http).await?;
    reserve_for(
        &app,
        6,
        "a",
        100,
        "Friday’s dinner",
        json!({"uncertain":[],"evidence":[]}),
    )
    .await?;
    let edit = button(&http, "Edit amount").await?;
    press(&app, 7, "b", &edit).await?;
    let prompt = db::query!("SELECT provider_ref FROM effects ORDER BY id DESC LIMIT 1")
        .scalar()
        .await?
        .unwrap();
    let mut change = message(8, "b", "€40");
    change["message"]["message_id"] = json!(110);
    change["message"]["reply_to_message"] = bot_message(prompt);
    post(&app, change).await;
    drain().await?;
    assert!(last(&http).to_string().contains("approve again"));
    buy(&app, &http, 9, 1000, false).await?;
    assert!(last(&http).to_string().contains("approve again"));
    let fresh = button(&http, "Approve").await?;
    press(&app, 11, "a", &fresh).await?;
    press(&app, 12, "b", &fresh).await?;
    let answer = ask_why(
        &app,
        &http,
        13,
        &["dinner", "€40"],
        None,
        "Why did we reserve €40 for dinner?",
    )
    .await?;
    assert!(
        answer.contains("Telegram message #110") && !answer.contains("message #100"),
        "{answer}"
    );
    let found = find_notes(&s, &["dinner".into()]).await?;
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].author, found[0].source_message_id), (202, Some(110)));
    Ok(())
}

#[laravel::test(app = household)]
async fn amount_clarification_keeps_its_source_through_a_second_question_and_refresh(
    app: Application,
) -> laravel::Result<()> {
    let http = replies(200);
    let s = setup(&app, &http).await?;
    reserve_for(
        &app,
        6,
        "b",
        100,
        "Friday’s dinner",
        json!({"uncertain":["amount","category"],"evidence":[]}),
    )
    .await?;
    for (id, field) in [(7, "€40"), (8, "groceries")] {
        let prompt = db::query!("SELECT provider_ref FROM effects ORDER BY id DESC LIMIT 1")
            .scalar()
            .await?
            .unwrap();
        send(&app, id, field, prompt).await;
        drain().await?;
    }
    assert!(!last(&http).to_string().contains("approve again"));
    buy(&app, &http, 9, 1000, false).await?;
    assert!(last(&http).to_string().contains("approve again"));
    let fresh = button(&http, "Approve").await?;
    press(&app, 11, "a", &fresh).await?;
    press(&app, 12, "b", &fresh).await?;
    let found = find_notes(&s, &["dinner".into()]).await?;
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].author, found[0].source_message_id), (202, Some(7)));
    Ok(())
}
