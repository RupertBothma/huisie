use super::*;
use app::household::{
    budget::{Balance, read_budget},
    intake::{Intake, IntakeAgent},
    wall_now,
    worker::work_once,
};
use laravel::{ai::Agent, db, time::Timestamp};
use std::sync::atomic::{AtomicI64, Ordering};

pub fn replies(start: i64) -> client::HttpFake {
    let next = AtomicI64::new(start);
    telegram()
        .with(
            "*/sendMessage",
            move |_: &client::Request| json!({"ok":true,"result":{"message_id":next.fetch_add(1,Ordering::Relaxed)}}),
        )
        .with("*/answerCallbackQuery", json!({"ok":true,"result":true}))
}

pub async fn drain() -> laravel::Result<()> {
    for _ in 0..24 {
        if !work_once().await? {
            return Ok(());
        }
    }
    panic!("worker did not become idle")
}

pub fn last(http: &client::HttpFake) -> Value {
    http.sent()
        .into_iter()
        .rev()
        .find(|r| r.url().ends_with("/sendMessage"))
        .unwrap()
        .data()
        .clone()
}

pub async fn button(http: &client::HttpFake, label: &str) -> laravel::Result<(i64, String)> {
    let reply = last(http);
    let token = reply["reply_markup"]["inline_keyboard"]
        .as_array()
        .expect("expected action buttons")
        .iter()
        .flat_map(|row| row.as_array().unwrap())
        .find(|b| b["text"].as_str().unwrap().starts_with(label))
        .unwrap_or_else(|| panic!("missing {label}"))["callback_data"]
        .as_str()
        .unwrap()
        .to_owned();
    let message = db::query!("SELECT message_id FROM buttons WHERE token={token}")
        .scalar()
        .await?
        .unwrap_or_else(|| panic!("unbound {label} button"));
    Ok((message, token))
}

pub fn tap(id: i64, actor: &str, action: &(i64, String)) -> Value {
    json!({"update_id":id,"callback_query":{
        "id":format!("tap-{id}"),"message":bot_message(action.0),"data":action.1,
        "from":{"id":cases()["actors"][actor],"is_bot":false}
    }})
}

pub async fn leased_tap(app: &Application, id: i64, actor: &str, key: &(i64, String)) -> laravel::Result<Scope> {
    post(app, tap(id, actor, key)).await;
    let until = wall_now() + 60;
    let row = db::query!(
        "UPDATE inbox SET state='leased',attempts=1,lease_until={until}
         WHERE update_id={id} AND state='new' RETURNING id"
    )
    .update_returning()
    .await?
    .unwrap();
    let mut s = scope(actor, row.try_get("id")?, 1);
    s.inbox_attempt = Some(1);
    Ok(s)
}

pub async fn send(app: &Application, id: i64, text: &str, to: i64) {
    let mut update = message(id, "b", text);
    update["message"]["reply_to_message"] = bot_message(to);
    post(app, update).await;
}

pub async fn voice_to_text_prompt(app: &Application, http: &client::HttpFake, id: i64, to: i64) -> laravel::Result<()> {
    let mut update = message(id, "b", "");
    update["message"].as_object_mut().unwrap().remove("text");
    update["message"]["voice"] = json!({"file_id":"voice-edit"});
    update["message"]["reply_to_message"] = bot_message(to);
    post(app, update).await;
    drain().await?;
    let answer = last(http);
    let text = answer["text"].as_str().unwrap();
    assert!(text.contains("in text") && text.contains("original"));
    assert!(answer["reply_markup"].is_null());
    http.assert_not_sent(|r| r.url().ends_with("/getFile") && r.data()["file_id"] == "voice-edit");
    Ok(())
}

pub async fn seed(app: &Application) -> laravel::Result<Scope> {
    let fixture = &cases()["seed"];
    app.travel_to(fixture["as_of"].as_str().unwrap().parse::<Timestamp>()?);
    seed_at_wall(app).await
}

pub async fn seed_goals(app: &Application) -> laravel::Result<Scope> {
    let s = seed(app).await?;
    let fixture = &cases()["seed"];
    let capacity = fixture["monthly_capacity"].as_i64().unwrap();
    let target = fixture["efteling"]["target"].as_i64().unwrap();
    let saved = fixture["efteling"]["deposited"].as_i64().unwrap();
    let emergency = fixture["protected"]["emergency"].as_i64().unwrap();
    let [a, b, c] = serde_json::from_value::<[i64; 3]>(fixture["monthly_plan"].clone())?;
    db::query!("INSERT INTO goal_plans(chat_id,capacity) VALUES({s.chat_id},{capacity})")
        .insert()
        .await?;
    db::query!(
        "INSERT INTO goals(chat_id,name,target,monthly,protected,priority,status) VALUES
        ({s.chat_id},'Efteling',{target},{a},0,1,'active'),
        ({s.chat_id},'Cape Town',NULL,{b},0,2,'active'),
        ({s.chat_id},'Emergency fund',NULL,{c},{emergency},3,'active')"
    )
    .insert()
    .await?;
    db::query!(
        "INSERT INTO goal_deposits(chat_id,goal_id,amount,deposit_date)
        SELECT chat_id,id,{saved},'2027-01-01' FROM goals WHERE chat_id={s.chat_id} AND name='Efteling'"
    )
    .insert()
    .await?;
    Ok(s)
}

pub async fn seed_at_wall(app: &Application) -> laravel::Result<Scope> {
    let fixture = &cases()["seed"];
    let s = proofs(app).await?;
    drain().await?;
    let limit = fixture["limit"].as_i64().unwrap();
    let period = fixture["period"].as_str().unwrap();
    let category = fixture["category"].as_str().unwrap();
    let opening = &fixture["confirmed"][0];
    let amount = opening["amount"].as_i64().unwrap();
    let date = opening["date"].as_str().unwrap();
    let action = serde_json::to_string(&cases()["confirmation_replay"]["operation"])?;
    let now = wall_now();
    db::query!(
        "INSERT INTO budgets(chat_id,period,category,limit_cents,revision)
        VALUES ({s.chat_id},{period},{category},{limit},1)"
    )
    .insert()
    .await?;
    db::query!(
        "INSERT INTO drafts(id,chat_id,update_id,request_index,actor_id,access_epoch,purpose,status,expires_at)
        VALUES(6,{s.chat_id},{s.update_id},0,{s.actor_id},1,'intake','consumed',{now})"
    )
    .insert()
    .await?;
    db::query!(
        "INSERT INTO confirmations(chat_id,draft_id,version,action,actor_id,result_id)
        VALUES({s.chat_id},6,1,{action},{s.actor_id},1)"
    )
    .insert()
    .await?;
    db::query!(
        "INSERT INTO expenses(id,chat_id,period,category,amount,on_date,shop,actor_id,recorded_at,draft_id,version,action)
         VALUES(1,{s.chat_id},{period},{category},{amount},{date},'opening',{s.actor_id},{now},6,1,{action})"
    )
    .insert()
    .await?;
    Ok(s)
}

pub fn expense(amount: i64) -> Intake {
    serde_json::from_value(json!({"requests":[{"expense":{
        "amount":amount,"category":"groceries","shop":cases()["dinner"]["receipt"]["shop"],
        "checks":{"uncertain":[],"evidence":[]}
    }}]}))
    .unwrap()
}

pub async fn preview(app: &Application, id: i64, amount: i64) -> laravel::Result<()> {
    let _model = IntakeAgent::fake().reply(expense(amount)).prevent_stray_prompts();
    send(
        app,
        id,
        &format!(
            "I paid €{}.{:02} for groceries at Albert Heijn.",
            amount / 100,
            amount % 100
        ),
        80,
    )
    .await;
    drain().await
}

pub async fn buy(
    app: &Application,
    http: &client::HttpFake,
    id: i64,
    amount: i64,
    linked: bool,
) -> laravel::Result<()> {
    preview(app, id, amount).await?;
    let label = if linked {
        "Use Friday’s dinner"
    } else {
        "Confirm purchase"
    };
    post(app, tap(id + 1, "a", &button(http, label).await?)).await;
    drain().await
}

pub async fn check(s: &Scope, name: &str) -> laravel::Result<Balance> {
    let b = read_budget(s, "2027-01").await?;
    let cases = cases();
    assert_eq!(
        cases["ledger_columns"],
        json!(["spent", "outstanding", "available", "pending"])
    );
    assert_eq!(
        json!([b.spent, b.outstanding, b.available, b.pending]),
        cases["ledger"][name],
        "{name}"
    );
    Ok(b)
}

pub fn question() -> Intake {
    serde_json::from_value(json!({"requests":[
        {"search":{"terms":["bread"],"checks":{"uncertain":[],"evidence":[]}}},
        {"budget":{"category":"groceries","checks":{"uncertain":[],"evidence":[]}}}
    ]}))
    .unwrap()
}

pub fn private_dir() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

pub async fn hold(s: &Scope) -> laravel::Result<()> {
    let fixture = &cases()["dinner"]["reserve"];
    let amount = fixture["amount"].as_i64().unwrap();
    let purpose = fixture["purpose"].as_str().unwrap();
    db::query!(
        "INSERT INTO reservations(chat_id,period,category,amount,purpose,decision_id)
        VALUES({s.chat_id},'2027-01','groceries',{amount},{purpose},1)"
    )
    .insert()
    .await?;
    db::query!(
        "UPDATE budgets SET revision=revision+1 WHERE chat_id={s.chat_id} AND period='2027-01' AND category='groceries'"
    )
    .update()
    .await?;
    Ok(())
}
