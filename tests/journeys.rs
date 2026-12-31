#[path = "support/pi_provider.rs"]
pub mod pi_provider;
#[path = "support/process.rs"]
mod process;
pub mod support;

use process::{Card, Household, LINK, succeeds};
use serde_json::{Value, json};
use support::cases;

#[tokio::test]
async fn deployment_checks_read_access_without_sending_or_proving_membership() {
    let home = Household::new().await;
    home.migrate();
    home.seed();
    let check = || tokio::process::Command::from(home.command());
    let offline = check().arg("huisie:check").output().await.unwrap();
    assert!(offline.status.success(), "offline check failed");
    assert_eq!(home.providers().group_lookups, 0);
    assert_eq!(home.providers().calendar_lists, 0);
    for missing in [
        "TELEGRAM_BOT_TOKEN",
        "HUISIE_PHOTO_DIR",
        "GOOGLE_CALENDAR_ID",
        "PI_PROVIDER",
    ] {
        let out = check().arg("huisie:check").env_remove(missing).output().await.unwrap();
        assert!(!out.status.success(), "accepted missing {missing}");
    }
    let run = |mut command: tokio::process::Command| async move {
        let out = command.args(["huisie:check", "--online"]).output().await.unwrap();
        for bytes in [&out.stdout, &out.stderr] {
            let log = String::from_utf8_lossy(bytes);
            assert!(!log.contains("404:fixture") && !log.contains(support::SECRET));
        }
        out.status.success()
    };
    assert!(run(check()).await);
    assert_eq!(home.providers().group_lookups, 1);
    assert_eq!(home.providers().calendar_lists, 1);
    let mut wrong_bot = check();
    wrong_bot.env("TELEGRAM_BOT_USERNAME", "WrongBot");
    assert!(!run(wrong_bot).await);
    assert_eq!(home.providers().calendar_lists, 1);
    home.providers().read_only = true;
    assert!(!run(check()).await);
    assert_eq!(home.providers().calendar_lists, 2);
    assert_eq!(home.providers().inserts, 0);
    assert_eq!(home.messages(), 0);
    assert_eq!(home.number("SELECT proof_a+proof_b FROM household").await, 0);
    assert_eq!(home.number("SELECT COUNT(*) FROM inbox").await, 0);
}

#[tokio::test]
async fn dinner_survives_restart() {
    let (mut home, _, _) = dinner().await;
    let dinner = &cases()["dinner"];
    home.scene(&dinner["reminder"]["fixed_at"]).await;
    let due = home.tick(1).await.unwrap();
    due.shows(&[
        "Reminder for both partners",
        "start the dough",
        "Thursday 7 January 2027 at 17:00",
    ]);
    assert!(home.tick(0).await.is_none());
    let claimed = home.press("b", &due, "I’ll take it").await;
    claimed.shows(&["Partner B took this task"]);
    home.tap("a", &due, "I’ll take it").await;
    assert_eq!(
        json!(home.number("SELECT owner_id FROM reminders").await),
        cases()["actors"]["b"]
    );
    let answer = home
        .reply(
            "b",
            &claimed,
            json!({"text":dinner["why"]["input"]}),
            json!([{"why":{"terms":["45"],"checks":{"uncertain":[],"evidence":[{"field":"amount","text":"€45"}]}}}]),
        )
        .await;
    answer.shows(&[
        dinner["why"]["answer"].as_str().unwrap(),
        "Partner A and Partner B",
        "2 January 2027",
    ]);
    home.press("b", &answer, "Open shared decision").await.shows(&[
        "Shared decision",
        "2 January 2027",
        "Partner A",
        "Partner B",
        "€45",
        "Friday’s dinner",
    ]);
    let events = home.number("SELECT count(*) FROM events WHERE status='active'").await;
    let reminders = home.number("SELECT count(*) FROM reminders").await;
    let deliveries = home
        .number(
            "SELECT count(*) FROM effects WHERE reminder_id IS NOT NULL AND state='done' AND provider_ref IS NOT NULL",
        )
        .await;
    let decisions = home.number("SELECT count(*) FROM decisions").await;
    assert_eq!((events, reminders, deliveries, decisions), (1, 1, 1, 1));
}

async fn ask_dinner(home: &mut Household, to: &Card) -> Card {
    let fixture = cases();
    let mut script = fixture["agent_contract"]["example_calls"].as_array().unwrap().clone();
    script.push(fixture["agent_contract"]["plan"].clone());
    home.plan(script);
    home.reply(
        "b",
        to,
        json!({"text":fixture["dinner"]["ask"]["input"]}),
        json!([{"search":{"terms":["bread"]}},{"budget":{"category":"groceries","purpose":"Friday’s dinner"}}]),
    )
    .await
}

async fn dinner() -> (Household, Card, Card) {
    let (mut home, note) = october().await;
    let fixture = cases();
    let dinner = &fixture["dinner"];
    home.scene(&fixture["seed"]["as_of"]).await;
    let mut fields = dinner["receipt"].clone();
    fields.as_object_mut().unwrap().remove("by");
    let receipt = home
        .reply(
            "a",
            &note,
            json!({"photo":[{"file_id":"photo.jpg"}]}),
            json!([{"receipt":fields}]),
        )
        .await;
    receipt.shows(&["Albert Heijn", "€38.60"]);
    assert_eq!(home.number("SELECT count(*) FROM expenses").await, 0);
    let saved = home.press("a", &receipt, "Save").await;
    saved.shows(&["€324 spent", "€126 available", "0 pending"]);
    let answer = ask_dinner(&mut home, &saved).await;
    answer.shows(&[
        "1 large sourdough loaf",
        "serves 6",
        "Partner A",
        "10 October 2026",
        "€126 available",
        "0 pending",
    ]);
    assert_eq!(json!(answer.labels()), dinner["ask"]["actions"]);
    assert_eq!(home.providers().results[1]["available"], 12600);
    assert_eq!(home.providers().results[2]["after"], 8100);
    assert_eq!(
        home.number(
            "SELECT (SELECT count(*) FROM proposals)+(SELECT count(*) FROM events)+(SELECT count(*) FROM votes)"
        )
        .await,
        0
    );
    let original = home.press("b", &answer, "Open 10 October note").await;
    original.shows(&[
        dinner["note"]["input"].as_str().unwrap(),
        "Partner A",
        "10 October 2026",
    ]);
    let purchases = home.press("b", &answer, "Show purchases").await;
    purchases.shows(&["Albert Heijn", "€38.60", "€285.40", "Imported fictional opening"]);
    home.tap("b", &purchases, "Open receipt #1 · 2027-01-02 · €38.60").await;
    assert_eq!(home.providers().photos, 1);
    let prompt = home.press("b", &answer, "Plan dinner").await;
    let intent = json!([
        {"event":{"title":"Dinner with friends","change":"add","date":"2027-01-08","local_time":"18:30",
                  "end_time":"21:00","place":"home","guests":6}},
        {"reminder":{"purpose":"shop","for_event":"Dinner with friends","date":"2027-01-07","recipients":"both"}}
    ]);
    let event = home
        .reply("b", &prompt, json!({"text":dinner["event"]["input"]}), intent)
        .await;
    event.shows(&[
        "Friday 8 January 2027 18:30–21:00",
        "home",
        "6 guests",
        "shop",
        "Thursday 7 January at 17:00",
    ]);
    let booked = home.press("b", &event, "Event only").await;
    booked.shows(&[
        LINK,
        "Friday 8 January 2027",
        "10 October 2026",
        "both partners",
        "start the dough",
        "Thursday 7 January 2027 at 17:00",
    ]);
    assert_eq!(home.providers().inserts, 1);
    assert_eq!(home.number("SELECT count(*) FROM reminders").await, 0);
    let accepted = home.press("b", &booked, "Accept reminder").await;
    accepted.shows(&["Reminder set for both partners", "start the dough"]);
    assert_eq!(
        home.number(
            "SELECT count(*) FROM reminders WHERE purpose='start the dough'
                     AND recipient_id IS NULL AND fixed_local='2027-01-07 17:00'"
        )
        .await,
        1
    );
    let proposal = home.press("b", &answer, "Propose €45").await;
    proposal.shows(&[
        "Awaiting approval",
        "Suggested by Huisie",
        "€126 available now",
        "€81 available after approval",
    ]);
    assert_eq!(home.number("SELECT count(*) FROM votes").await, 0);
    home.press("a", &proposal, "Approve")
        .await
        .shows(&["1 of 2 approved", "€126 available now"]);
    assert_eq!(home.number("SELECT count(*) FROM reservations").await, 0);
    home.press("b", &proposal, "Approve")
        .await
        .shows(&["Applied", "€324 spent", "€45 reserved", "€81 available"]);
    let (spent, held, free) = ledger(&home).await;
    assert_eq!((spent, held, free), (32400, 4500, 8100));
    let monthly = [
        home.number("SELECT monthly FROM goals WHERE name='Efteling'").await,
        home.number("SELECT monthly FROM goals WHERE name='Cape Town'").await,
        home.number("SELECT monthly FROM goals WHERE name='Emergency fund'")
            .await,
    ];
    assert_eq!(monthly, [10000, 10000, 10000]);
    assert_eq!(
        home.number("SELECT (SELECT count(*) FROM goal_rates)+(SELECT count(*) FROM goal_overrides)")
            .await,
        0
    );
    (home, original, accepted)
}

async fn ledger(home: &Household) -> (i64, i64, i64) {
    let spent = home
        .number("SELECT opening_cents + (SELECT sum(amount) FROM confirmed_expenses) FROM budgets")
        .await;
    let held = home.number("SELECT sum(outstanding) FROM unspent_reservations").await;
    let limit = home.number("SELECT limit_cents FROM budgets").await;
    (spent, held, limit - spent - held)
}

async fn october() -> (Household, Card) {
    let mut home = Household::new().await;
    home.migrate();
    home.seed();
    assert_eq!(
        home.number("SELECT proof_a+proof_b+opt_in_a+opt_in_b FROM household")
            .await,
        0
    );
    assert_eq!(
        home.number(
            "SELECT (SELECT count(*) FROM notes)+(SELECT count(*) FROM expenses)
        +(SELECT count(*) FROM confirmations)+(SELECT count(*) FROM votes)+(SELECT count(*) FROM events)
        +(SELECT count(*) FROM decisions)+(SELECT count(*) FROM receipts)+(SELECT count(*) FROM reminders)"
        )
        .await,
        0
    );
    let note = &cases()["dinner"]["note"];
    home.scene(&note["at"]).await;
    let welcome = home.verify().await;
    let wording = note["input"].as_str().unwrap();
    let intent = json!([{"note":{"wording":wording,"labels":note["labels"],
        "quantity":1,"unit":"large sourdough loaf","serves":6}}]);
    let preview = home
        .reply("a", &welcome, json!({"voice":{"file_id":"voice.oga"}}), intent)
        .await;
    preview.shows(&[wording, "both partners"]);
    assert_eq!(home.number("SELECT count(*) FROM notes").await, 0);
    let saved = home.press("a", &preview, "Remember for both of us").await;
    saved.shows(&["Saved for both partners", wording, "10 October 2026"]);
    assert_eq!(
        home.number(
            "SELECT count(*) FROM drafts d WHERE d.status='pending' AND NOT (
        d.purpose='note_menu' AND d.reply_message_id IS NOT NULL AND EXISTS (
          SELECT 1 FROM notes n WHERE n.chat_id=d.chat_id AND n.id=d.note_id AND n.version=d.note_version))"
        )
        .await,
        0
    );
    assert_eq!(
        home.number("SELECT count(*) FROM inbox WHERE state!='done' OR payload IS NOT NULL")
            .await,
        0
    );
    assert_eq!(
        home.number("SELECT count(*) FROM effects WHERE state!='done' OR provider_ref IS NULL")
            .await,
        0
    );
    (home, saved)
}

#[tokio::test]
async fn a_renamed_fictional_database_cannot_be_opened_in_normal_mode() {
    let home = Household::new().await;
    home.migrate();
    home.rename_database();
    for args in [
        &["serve", "--host", "127.0.0.1", "--port", "0"][..],
        &["huisie:work", "--once"],
        &["huisie:tick"],
        &["migrate", "--force"],
    ] {
        home.assert_refused(args, false).await;
    }
    home.assert_refused(&["huisie:tick"], true).await;
}

#[tokio::test]
async fn demo_seed_requires_an_empty_bound_installation() {
    let normal = Household::new().await;
    assert!(succeeds(normal.normal().args(["migrate", "--force"])));
    assert!(succeeds(
        normal.normal().env_remove("TELEGRAM_BOT_TOKEN").arg("huisie:tick")
    ));
    assert!(!succeeds(normal.normal().arg("huisie:demo-seed")));
    assert!(!succeeds(normal.command().arg("huisie:demo-seed")));
    assert!(!succeeds(normal.command().arg("migrate")));
    assert_eq!(normal.number("SELECT count(*) FROM household").await, 0);

    let demo = Household::new().await;
    demo.migrate();
    assert!(!succeeds(
        demo.command()
            .env_remove("HUISIE_FICTIONAL_DATABASE_URL")
            .arg("huisie:demo-seed")
    ));
    demo.seed_race().await;
    assert!(!succeeds(demo.command().arg("huisie:demo-seed")));
    assert_eq!(demo.number("SELECT count(*) FROM household").await, 1);
    assert_eq!(demo.number("SELECT count(*) FROM goals").await, 3);
    assert_eq!(demo.number("SELECT count(*) FROM inbox").await, 0);
    assert_eq!(demo.number("SELECT opening_cents FROM budgets").await, 28540);
    assert_eq!(demo.number("SELECT count(*) FROM drafts").await, 0);
}

#[tokio::test]
async fn upgrade_without_seeding_reclaims_an_expired_lease() {
    let mut home = Household::new().await;
    home.migrate();
    let scene = &cases()["seed"]["as_of"];
    home.scene(scene).await;
    home.verify().await;
    home.interrupted_start().await;
    home.migrate();
    assert!(!succeeds(home.command().arg("huisie:demo-seed")));
    home.scene(scene).await;
    home.send("b", "/start").await.shows(&["both verified"]);
    assert_eq!(
        home.number("SELECT count(*) FROM inbox WHERE state='done' AND attempts=2 AND payload IS NULL")
            .await,
        1
    );
    assert_eq!(home.number("SELECT count(*) FROM budgets").await, 0);
    assert_eq!(home.number("SELECT count(*) FROM goals").await, 0);
}

#[tokio::test]
async fn forget_preserves_commitments() {
    let (mut home, original, accepted) = dinner().await;
    let edit = home.press("a", &original, "Correct").await;
    let text = "Two large sourdough loaves for six.";
    let preview = home
        .reply(
            "a",
            &edit,
            json!({"text":text}),
            json!([{"note":{"wording":text,
        "quantity":2,"unit":"large sourdough loaves","serves":6,"labels":["bread"]}}]),
        )
        .await;
    let source = home.update;
    let corrected = home.press("a", &preview, "Remember for both of us").await;
    let answer = ask_dinner(&mut home, &corrected).await;
    let message = format!("Telegram message #{source}");
    answer.shows(&["2 large sourdough loaves", "serves 6", "€81 available", &message]);
    assert!(!answer.text().contains("suurdeegbrood"));
    let latest = home.press("b", &answer, "Open 10 October note").await;
    latest.shows(&[text, &message, "edited by Partner A"]);
    let options = home.press("b", &corrected, "Change plan").await;
    options.shows(&["Based on Partner A", "start the dough"]);
    let suggestion = home.press("b", &options, "1 hour before").await;
    suggestion.shows(&["60 minutes before"]);
    assert_eq!(
        home.number(
            "SELECT count(*) FROM drafts d JOIN notes n
        ON n.chat_id=d.chat_id AND n.id=d.note_id AND n.version=d.note_version
        WHERE d.purpose='reminder' AND d.status='pending' AND n.quantity=2"
        )
        .await,
        1
    );
    let review = home.press("b", &latest, "Forget").await;
    review.shows(&[text, "Accepted records stay"]);
    let forgotten = home.press("b", &review, "Forget").await;
    assert!(home.tap("a", &suggestion, "Save changes").await.is_none());
    let missing = ask_dinner(&mut home, &forgotten).await;
    missing.shows(&["How much bread", "€81 available"]);
    assert!(!missing.labels().iter().any(|label| label.contains("note")));
    assert!(!missing.text().contains("loaves"));
    assert_eq!(home.providers().results[0]["notes"], json!([]));
    let note_hits = home
        .number("SELECT count(*) FROM memory_fts WHERE memory_fts MATCH 'bread OR sourdough OR suurdeegbrood'")
        .await;
    let pending_suggestions = home
        .number(
            "SELECT count(*) FROM drafts WHERE purpose='reminder' AND note_id IS NOT NULL
         AND (status='pending' OR payload IS NOT NULL)",
        )
        .await;
    let accepted_reminders = home
        .number("SELECT count(*) FROM reminders WHERE status='pending' AND fixed_local='2027-01-07 17:00'")
        .await;
    let events = home.number("SELECT count(*) FROM events WHERE status='active'").await;
    let decisions = home.number("SELECT count(*) FROM decisions").await;
    let free = ledger(&home).await.2;
    assert_eq!(
        (
            note_hits,
            pending_suggestions,
            accepted_reminders,
            events,
            decisions,
            free
        ),
        (0, 0, 1, 1, 1, 8100)
    );
    let independent = home.press("b", &accepted, "Change plan").await;
    independent.shows(&["start the dough", "17:00"]);
    assert!(!independent.text().contains("bread note"));
    assert!(independent.labels().contains(&"Save changes"));
}

#[tokio::test]
async fn march_survives_restart() {
    let mut home = Household::new().await;
    let fixture = cases();
    let goals = &fixture["goals"];
    home.migrate();
    home.seed();
    home.scene(&fixture["seed"]["as_of"]).await;
    let welcome = home.verify().await;
    home.plan(pi_provider::trip_script(2, false, false));
    let march = home
        .reply(
            "a",
            &welcome,
            json!({"text":goals["a"]}),
            json!([{"scenario":{"purpose":"Efteling","amount":45000,"date":"2027-02-28"}}]),
        )
        .await;
    march.shows(&["Efteling", "€450", "28 February", "31 March"]);
    home.plan(pi_provider::trip_script(2, true, false));
    let meeting = home
        .reply(
            "b",
            &march,
            json!({"text":goals["b"]}),
            json!([{"event":{"title":"Discuss savings","date":"2027-01-03","local_time":"10:00","end_time":"10:20"}}]),
        )
        .await;
    meeting.shows(&["busy", "11:30–11:50", "Cape Town", "Emergency", "€100"]);
    assert_eq!(home.providers().results[3]["intervals"][0]["start"], "11:30");
    home.plan(pi_provider::trip_script(2, false, false));
    let april = home
        .reply(
            "a",
            &meeting,
            json!({"text":goals["follow_up"]}),
            json!([{"scenario":{"purpose":"","date":"2027-03-31"}}]),
        )
        .await;
    assert_eq!(home.providers().results[1]["cape_town_gap"], 10000);
    assert_eq!(home.providers().results[2]["cape_town_gap"], 0);
    assert_eq!(home.providers().inserts, 0);
    home.providers().lose_insert = true;
    let booked = home.press("a", &april, "Add 11:30").await;
    booked.shows(&[
        LINK,
        "Sunday 3 January",
        "11:30–11:50",
        "28 February",
        "31 March",
        "€300",
        "€150",
        "€50",
        "€100",
    ]);
    assert!(booked.labels().contains(&"Choose April"));
    home.tap("b", &april, "Add 11:30").await;
    assert_eq!(home.providers().inserts, 1);
    assert!(home.providers().reads > 0);
    assert_eq!(
        home.number("SELECT count(*) FROM event_operations WHERE state='saved'")
            .await,
        1
    );
    assert_eq!(home.number("SELECT count(*) FROM events").await, 1);
    assert_eq!(home.number("SELECT revision FROM goal_plans").await, 1);
    assert_eq!(home.number("SELECT count(*) FROM proposals").await, 0);

    let proposal = home.press("a", &booked, "Choose March").await;
    proposal.shows(&["Awaiting approval", "January", "February", "€150", "€50", "€100"]);
    assert_eq!(home.number("SELECT count(*) FROM votes").await, 0);
    home.press("a", &proposal, "Approve").await.shows(&["1 of 2 approved"]);
    home.tap("a", &proposal, "Approve").await;
    assert_eq!(home.number("SELECT count(*) FROM votes").await, 1);
    let edit = home.press("b", &proposal, "Edit amount").await;
    let fresh = home.reply("b", &edit, json!({"text":"€450"}), Value::Null).await;
    fresh.shows(&["Both partners must approve again", "€450"]);
    home.tap("b", &proposal, "Approve").await;
    assert_eq!(home.number("SELECT count(*) FROM votes WHERE version=2").await, 0);
    home.press("b", &fresh, "Approve").await.shows(&["1 of 2 approved"]);
    assert_eq!(home.number("SELECT count(*) FROM goal_overrides").await, 0);
    let applied = home.press("a", &fresh, "Approve").await;
    applied.shows(&["Applied", "No actual deposit was recorded"]);
    home.scene(&fixture["seed"]["as_of"]).await;
    let why = home
        .reply(
            "b",
            &applied,
            json!({"text":goals["why"]}),
            json!([{"why":{"terms":["Cape Town"]}}]),
        )
        .await;
    why.shows(&[
        "2 January 2027",
        "Partner A and Partner B",
        "January",
        "February",
        "€50 per month",
        "to fund Efteling",
        "Back to €100 in March 2027",
        "Emergency fund €100",
    ]);
    home.press("b", &why, "Open shared decision").await.shows(&[
        "Shared decision",
        "version 2",
        "Partner A",
        "Partner B",
        "28 February",
        "€100",
    ]);
    home.press("b", &why, "Check actual deposits")
        .await
        .shows(&["Efteling", "€150"]);
    let approved_decisions = home.number("SELECT count(*) FROM decisions").await;
    let cape_town_gap = home
        .number(
            "SELECT sum(g.monthly-o.monthly) FROM goals g JOIN goal_overrides o
        ON o.chat_id=g.chat_id AND o.goal_id=g.id WHERE g.name='Cape Town' AND o.period IN ('2027-01','2027-02')",
        )
        .await;
    let actual_saved = home
        .number(
            "SELECT sum(d.amount) FROM goal_deposits d JOIN goals g ON g.chat_id=d.chat_id
        AND g.id=d.goal_id WHERE g.name='Efteling'",
        )
        .await;
    assert_eq!((approved_decisions, cape_town_gap, actual_saved), (1, 10000, 15000));
    assert_eq!(
        home.number("SELECT count(*) FROM goal_overrides WHERE period>='2027-03'")
            .await,
        0
    );
    assert_eq!(
        home.number("SELECT monthly FROM goals WHERE name='Cape Town'").await,
        10000
    );
    assert_eq!(
        home.number("SELECT protected FROM goals WHERE name='Emergency fund'")
            .await,
        10000
    );
}

fn private_command(house: &Household) -> std::process::Command {
    let mut cmd = house.normal();
    for key in [
        "GOOGLE_CALENDAR_ID",
        "TELEGRAM_CHAT_ID",
        "TELEGRAM_BOT_TOKEN",
        "TELEGRAM_BOT_USERNAME",
        "TELEGRAM_WEBHOOK_SECRET",
        "PARTNER_A_ID",
        "PARTNER_B_ID",
        "HUISIE_PHOTO_DIR",
        "PI_PROVIDER",
        "PI_MODEL",
    ] {
        cmd.env_remove(key);
    }
    cmd.env("HUISIE_HOME", "true")
        .env("WORKOS_CLIENT_ID", "client_fixture")
        .env("HUISIE_EMAIL_A", "a@example.test")
        .env("HUISIE_EMAIL_B", "b@example.test")
        .env("APP_URL", "https://home.example.test")
        .env("APP_DEBUG", "false")
        .env("SESSION_DRIVER", "database")
        .env("SESSION_SECURE_COOKIE", "true")
        .env("SESSION_ENCRYPT", "true")
        .env("SESSION_LIFETIME", "120");
    cmd
}

#[tokio::test]
async fn private_and_rehearsal_databases_are_mutually_exclusive_even_during_upgrades() {
    let private = Household::new().await;
    assert!(succeeds(private_command(&private).args(["migrate", "--force"])));
    assert!(succeeds(private_command(&private).args(["huisie:check", "--online"])));
    assert!(succeeds(
        private_command(&private)
            .env("HUISIE_SPRITE", "true")
            .env("APP_URL", "https://my-home-abc.sprites.app")
            .arg("huisie:check")
    ));
    assert!(!succeeds(private_command(&private).arg("huisie:demo-seed")));
    assert!(!succeeds(private.command().arg("migrate")));
    assert!(!succeeds(private.normal().args(["migrate", "--force"])));
    for (key, value) in [
        ("APP_URL", "http://home.example.test"),
        ("APP_URL", "https://user@home.example.test"),
        ("HUISIE_DEMO_OFFSET_SECONDS", "0"),
        ("HUISIE_DEMO_BOT_ADMIN", "true"),
        ("HUISIE_SPRITE", "true"),
        ("HUISIE_TEST_TELEGRAM_PORT", "1"),
        ("APP_DEBUG", "true"),
        ("TELEGRAM_BOT_TOKEN", "123:incomplete"),
        ("SESSION_ENCRYPT", "false"),
        ("SESSION_SECURE_COOKIE", "false"),
        ("SESSION_LIFETIME", "121"),
        ("SESSION_DRIVER", "cookie"),
        ("HUISIE_EMAIL_B", "short"),
        ("WORKOS_CLIENT_ID", ""),
        ("HUISIE_EMAIL_A", ""),
        ("GOOGLE_CALENDAR_ID", "missingKey"),
    ] {
        assert!(
            !succeeds(private_command(&private).env(key, value).arg("huisie:check")),
            "accepted {key}"
        );
    }
    assert!(!succeeds(
        private_command(&private)
            .env("HUISIE_EMAIL_B", "A@example.test")
            .arg("huisie:check")
    ));
    assert_eq!(private.number("SELECT count(*) FROM home_access").await, 2);
    assert_eq!(private.number("SELECT count(*) FROM financial_profiles").await, 0);
    assert_eq!(private.number("SELECT count(*) FROM goals").await, 0);
    let demo = Household::new().await;
    demo.migrate();
    assert!(!succeeds(private_command(&demo).args(["migrate", "--force"])));
    assert_eq!(demo.number("SELECT count(*) FROM home_access").await, 0);
    assert!(succeeds(demo.command().arg("huisie:demo-seed")));
}
