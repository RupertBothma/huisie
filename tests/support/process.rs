use crate::{
    pi_provider,
    support::{HEADER, SECRET, bot_identity, bot_message, cases, ledger::tap, message},
};
use laravel::{
    Application,
    axum::{
        self, Json, Router,
        body::Bytes,
        extract::State,
        http::{Method, Uri, header::CONTENT_TYPE},
        response::{IntoResponse, Response},
    },
    config::Env,
    db,
    http::client::reqwest,
    time::Timestamp,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs,
    io::{BufRead, BufReader},
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::{net::TcpListener, task::JoinHandle, time::sleep};

pub const LINK: &str = "https://calendar.google.com/calendar/event?eid=fixture";
const EVENTS: &str = "/calendar/v3/calendars/family/events";
const BUILD: &str = match option_env!("HUISIE_BUILD_ID") {
    Some(id) => id,
    None => "local",
};

#[derive(Clone)]
pub struct Card {
    pub id: i64,
    body: Value,
}

impl Card {
    pub fn text(&self) -> &str {
        self.body["text"].as_str().unwrap()
    }

    pub fn shows(&self, parts: &[&str]) {
        for (index, part) in parts.iter().enumerate() {
            assert!(
                self.text().contains(part),
                "bot message #{} missing part #{}",
                self.id,
                index + 1
            );
        }
    }

    fn buttons(&self) -> impl Iterator<Item = &Value> {
        self.body["reply_markup"]["inline_keyboard"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|row| row.as_array().unwrap())
    }

    pub fn labels(&self) -> Vec<&str> {
        self.buttons().map(|b| b["text"].as_str().unwrap()).collect()
    }

    pub fn button(&self, label: &str) -> (i64, String) {
        let button = self
            .buttons()
            .find(|b| b["text"] == label)
            .unwrap_or_else(|| panic!("bot message #{} missing {label}", self.id));
        (self.id, button["callback_data"].as_str().unwrap().into())
    }
}

#[derive(Default)]
pub struct Providers {
    cards: Vec<Card>,
    pub group_lookups: usize,
    pub calendar_lists: usize,
    pub read_only: bool,
    intake: Option<Value>,
    script: VecDeque<Value>,
    pub results: Vec<Value>,
    event: Value,
    pub photos: usize,
    pub inserts: usize,
    pub reads: usize,
    pub lose_insert: bool,
}

impl Providers {
    fn respond(&mut self, path: &str, method: Method, body: Bytes) -> Response {
        let data = || serde_json::from_slice::<Value>(&body).expect("fixture expected JSON");
        let actors = &cases()["actors"];
        let result = match path {
            "/bot404:fixture/getMe" => return Json(bot_identity()).into_response(),
            "/bot404:fixture/getChatMemberCount" => {
                self.group_lookups += 1;
                json!(3)
            }
            "/bot404:fixture/getChatMember" => {
                let request = data();
                assert!(request["chat_id"] == actors["chat"]);
                let user = &request["user_id"];
                assert!(["a", "b", "bot"].iter().any(|key| actors[*key] == *user));
                json!({"user":{"id":user,"is_bot":user==&actors["bot"]},"status":"member"})
            }
            "/bot404:fixture/getFile" => json!({"file_path":data()["file_id"]}),
            "/file/bot404:fixture/voice.oga" => {
                return ([(CONTENT_TYPE, "audio/ogg")], b"OggS\x00fixture").into_response();
            }
            "/file/bot404:fixture/photo.jpg" => {
                return ([(CONTENT_TYPE, "image/jpeg")], b"\xff\xd8\xff\xe0fictional\xff\xd9").into_response();
            }
            "/bot404:fixture/answerCallbackQuery" => json!(true),
            "/bot404:fixture/sendPhoto" => {
                let image = b"\xff\xd8\xff\xe0fictional\xff\xd9";
                assert!(body.windows(image.len()).any(|part| part == image));
                assert!(String::from_utf8_lossy(&body).contains("name=\"protect_content\"\r\n\r\ntrue"));
                self.photos += 1;
                json!({"message_id":10_000+self.photos})
            }
            "/bot404:fixture/sendMessage" => {
                let body = data();
                assert!(body["chat_id"] == actors["chat"]);
                let id = self.cards.len() as i64 + 100;
                self.cards.push(Card { id, body });
                json!({"message_id":id})
            }
            "/v1/listen" => {
                assert!(body.starts_with(b"OggS"));
                let transcript = &cases()["dinner"]["note"]["input"];
                let words: Vec<_> = transcript
                    .as_str()
                    .unwrap()
                    .split_whitespace()
                    .map(|w| json!({"word":w,"confidence":0.99}))
                    .collect();
                return Json(json!({"results":{"channels":[{"alternatives":[
                    {"transcript":transcript,"words":words}
                ]}]}}))
                .into_response();
            }
            "/v1/responses" => {
                let request = data();
                assert!(request["store"] == false && request["model"] == "fixture");
                let fields = self.intake.take().expect("unexpected extraction");
                return Json(
                    json!({"status":"completed","output":[{"type":"message","role":"assistant",
                    "content":[{"type":"output_text","text":fields.to_string()}]}]}),
                )
                .into_response();
            }
            "/v1/chat/completions" => {
                let request = data();
                assert!(request["model"] == "probe" && request["stream"] == true);
                assert_eq!(request["tools"].as_array().unwrap().len(), 6);
                if request["messages"].as_array().unwrap().last().unwrap()["role"] == "tool" {
                    self.results.push(pi_provider::result(&request));
                }
                let step = self.script.pop_front().expect("unexpected Pi call");
                return (
                    [(CONTENT_TYPE, "text/event-stream")],
                    pi_provider::events(&step, self.results.len()),
                )
                    .into_response();
            }
            EVENTS if method == Method::GET => {
                self.calendar_lists += 1;
                if self.read_only {
                    return Json(json!({"accessRole":"reader","items":[],"nextSyncToken":"fixture"})).into_response();
                }
                let busy = &cases()["seed"]["busy"][0];
                let mut items = vec![json!({"id":"busy","status":"confirmed",
                    "start":{"dateTime":busy[0]},"end":{"dateTime":busy[1]}})];
                if !self.event.is_null() {
                    items.push(self.event.clone());
                }
                return Json(json!({"accessRole":"writer","items":items,"nextSyncToken":"fixture"})).into_response();
            }
            EVENTS if method == Method::POST => {
                self.inserts += 1;
                assert_eq!(self.inserts, 1, "Google got a duplicate write");
                self.event = data();
                self.event["htmlLink"] = json!(LINK);
                self.event["status"] = json!("confirmed");
                self.event["etag"] = json!("\"v1\"");
                return Json(self.event.clone()).into_response();
            }
            _ if method == Method::GET && path.starts_with(EVENTS) => {
                self.reads += 1;
                assert!(path == format!("{EVENTS}/{}", self.event["id"].as_str().unwrap()));
                return Json(self.event.clone()).into_response();
            }
            _ => panic!("unexpected provider request"),
        };
        Json(json!({"ok":true,"result":result})).into_response()
    }
}

async fn respond(State(state): State<Arc<Mutex<Providers>>>, method: Method, uri: Uri, body: Bytes) -> Response {
    let (response, lose) = {
        let mut provider = state.lock().unwrap();
        let lose = provider.lose_insert && method == Method::POST && uri.path() == EVENTS;
        (provider.respond(uri.path(), method, body), lose)
    };
    if lose {
        // Google accepted the insert, but the client will time out before getting a response.
        sleep(Duration::from_secs(8)).await;
    }
    response
}

struct Service(Child);

impl Service {
    fn launch(command: &mut Command, role: &str) -> Self {
        let mut service = Self(command.stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap());
        let mut line = String::new();
        BufReader::new(service.0.stderr.as_mut().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line.trim(), format!("huisie role={role} build={BUILD}"));
        service
    }

    fn running(&mut self) {
        assert!(self.0.try_wait().unwrap().is_none(), "compiled service exited early");
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub struct Household {
    services: Option<[Service; 2]>,
    db: db::Connection,
    provider: JoinHandle<()>,
    fixtures: Arc<Mutex<Providers>>,
    node_dir: PathBuf,
    port: u16,
    client: reqwest::Client,
    webhook: String,
    offset: i64,
    key: String,
    pub update: i64,
    root: TempDir,
}

impl Drop for Household {
    fn drop(&mut self) {
        self.services = None;
        self.provider.abort();
    }
}

fn database(root: &Path, file: &str) -> String {
    format!("sqlite://{}?mode=rwc", root.join(file).display())
}

pub fn succeeds(command: &mut Command) -> bool {
    command.output().unwrap().status.success()
}

impl Household {
    pub fn messages(&self) -> usize {
        self.providers().cards.len()
    }

    pub async fn new() -> Self {
        let root = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        let base = root.path();
        let project = Path::new(env!("CARGO_MANIFEST_DIR"));
        let node_dir = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .find(|dir| dir.is_absolute() && dir.join("node").is_file())
            .expect("Node.js >=22.19.0 must be available on PATH");
        assert!(
            project.join("pi/node_modules/.bin/pi").is_file(),
            "Run npm ci --prefix pi --ignore-scripts first"
        );
        fs::create_dir(base.join("app")).unwrap();
        symlink(project.join("pi"), base.join("app/pi")).unwrap();
        symlink(project.join("docs"), base.join("app/docs")).unwrap();
        fs::create_dir(base.join("photos")).unwrap();
        fs::set_permissions(base.join("photos"), fs::Permissions::from_mode(0o700)).unwrap();
        let key = laravel::str::random(32);
        let app = Application::configure()
            .replace_env(Env::from_iter([
                ("APP_ENV", "testing"),
                ("APP_KEY", &key),
                ("APP_BASE_PATH", base.to_str().unwrap()),
                ("DB_CONNECTION", "sqlite"),
                ("DATABASE_URL", &database(base, "test.sqlite")),
            ]))
            .create();
        let db = app.scope(async || db::default_connection()).await.unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let fixtures = Arc::new(Mutex::new(Providers::default()));
        let router = Router::new().fallback(respond).with_state(fixtures.clone());
        let provider = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        Self {
            services: None,
            db,
            provider,
            fixtures,
            node_dir,
            port,
            client,
            webhook: String::new(),
            offset: 0,
            key,
            update: 0,
            root,
        }
    }

    pub fn providers(&self) -> std::sync::MutexGuard<'_, Providers> {
        self.fixtures.lock().unwrap()
    }

    pub fn command(&self) -> Command {
        let base = self.root.path();
        let actors = &cases()["actors"];
        let url = database(base, "test.sqlite");
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_huisie"));
        cmd.current_dir(base.join("app"))
            .env_clear()
            .env("HOME", base)
            .env("PATH", &self.node_dir)
            .env("APP_BASE_PATH", base.join("app"))
            .env("APP_ENV", "testing")
            .env("APP_KEY", &self.key)
            .env("DB_CONNECTION", "sqlite")
            .env("DATABASE_URL", &url)
            .env("HUISIE_FICTIONAL_DATABASE_URL", &url)
            .env("HUISIE_DEMO_OFFSET_SECONDS", self.offset.to_string())
            .env("HUISIE_TEST_TELEGRAM_PORT", self.port.to_string())
            .env("HUISIE_PHOTO_DIR", base.join("photos"))
            .env("GOOGLE_CALENDAR_ID", "family")
            .env("TELEGRAM_WEBHOOK_SECRET", SECRET)
            .env("TELEGRAM_BOT_USERNAME", "HuisieBot")
            .env("TELEGRAM_BOT_TOKEN", format!("{}:fixture", actors["bot"]))
            .env("TELEGRAM_CHAT_ID", actors["chat"].to_string())
            .env("PARTNER_A_ID", actors["a"].to_string())
            .env("PARTNER_B_ID", actors["b"].to_string())
            .env("PI_PROVIDER", "fixture")
            .env("PI_MODEL", "probe")
            .stdin(Stdio::null());
        cmd
    }

    pub fn rename_database(&self) {
        let base = self.root.path();
        fs::rename(base.join("test.sqlite"), base.join("renamed.sqlite")).unwrap();
    }

    pub fn normal(&self) -> Command {
        let mut cmd = self.command();
        cmd.env("APP_ENV", "production")
            .env_remove("HUISIE_DEMO_OFFSET_SECONDS")
            .env_remove("HUISIE_TEST_TELEGRAM_PORT")
            .env_remove("HUISIE_FICTIONAL_DATABASE_URL");
        cmd
    }

    pub async fn assert_refused(&self, args: &[&str], default_connection: bool) {
        let mut cmd = self.normal();
        cmd.env("DATABASE_URL", database(self.root.path(), "renamed.sqlite"))
            .env_remove("TELEGRAM_BOT_TOKEN");
        if default_connection {
            cmd.env_remove("DB_CONNECTION");
        }
        let mut role = tokio::process::Command::from(cmd);
        let output = tokio::time::timeout(Duration::from_secs(5), role.args(args).kill_on_drop(true).output())
            .await
            .expect("normal role stayed up on a rehearsal database")
            .unwrap();
        assert!(!output.status.success(), "normal {args:?} opened a rehearsal database");
        assert!(String::from_utf8_lossy(&output.stderr).contains("Database designation"));
    }

    pub fn migrate(&self) {
        assert!(succeeds(self.command().arg("migrate")), "migration failed");
    }

    pub fn seed(&self) {
        assert!(
            succeeds(self.command().arg("huisie:demo-seed")),
            "huisie:demo-seed failed"
        );
    }

    pub async fn seed_race(&self) {
        let mut a = tokio::process::Command::from(self.command());
        let mut b = tokio::process::Command::from(self.command());
        let (a, b) = tokio::join!(
            a.arg("huisie:demo-seed").kill_on_drop(true).output(),
            b.arg("huisie:demo-seed").kill_on_drop(true).output()
        );
        assert_ne!(a.unwrap().status.success(), b.unwrap().status.success());
    }

    pub async fn number(&self, sql: &'static str) -> i64 {
        self.db.query(sql).scalar().await.unwrap().unwrap()
    }

    pub async fn scene(&mut self, time: &Value) {
        self.services = None;
        self.offset = time.as_str().unwrap().parse::<Timestamp>().unwrap().as_second() - Timestamp::now().as_second();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        self.webhook = format!("http://{address}/api/telegram");
        let mut command = self.command();
        command.args(["serve", "--host", "127.0.0.1", "--port", &address.port().to_string()]);
        drop(listener);
        let mut web = Service::launch(&mut command, "http");
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            web.running();
            if let Ok(result) = self.client.post(&self.webhook).send().await {
                assert_eq!(result.status().as_u16(), 403);
                break;
            }
            assert!(Instant::now() < until, "HTTP process did not start");
            sleep(Duration::from_millis(25)).await;
        }
        let worker = Service::launch(self.command().arg("huisie:work"), "worker");
        self.services = Some([web, worker]);
    }

    pub async fn verify(&mut self) -> Card {
        let prompt = self.send("a", "/start").await;
        prompt.shows(&["/verify"]);
        for (actor, proofs) in [("a", 1), ("b", 2)] {
            let mut proof = message(self.update + 1, actor, "/verify");
            proof["message"]["reply_to_message"] = bot_message(prompt.id);
            let reply = self.post(proof).await;
            if proofs == 1 {
                assert!(reply.is_none());
            } else {
                reply.expect("missing welcome").shows(&["both verified", "/next"]);
            }
            assert_eq!(self.number("SELECT proof_a+proof_b FROM household").await, proofs);
        }
        let first = self.send("a", "/notifications").await;
        self.press("a", &first, "Enable for me").await.shows(&["after both"]);
        assert_eq!(self.number("SELECT opt_in_a+opt_in_b FROM household").await, 1);
        let second = self.send("b", "/notifications").await;
        let done = self.press("b", &second, "Enable for me").await;
        done.shows(&["Both partners opted in"]);
        assert_eq!(self.number("SELECT opt_in_a+opt_in_b FROM household").await, 2);
        done
    }

    pub fn plan(&self, script: Vec<Value>) {
        let mut provider = self.providers();
        provider.script = script.into();
        provider.results.clear();
    }

    pub async fn send(&mut self, actor: &str, text: &str) -> Card {
        self.post(message(self.update + 1, actor, text))
            .await
            .expect("missing command response")
    }

    pub async fn reply(&mut self, actor: &str, to: &Card, body: Value, mut requests: Value) -> Card {
        let mut update = message(self.update + 1, actor, "");
        let msg = update["message"].as_object_mut().unwrap();
        msg.remove("text");
        msg.insert("reply_to_message".into(), bot_message(to.id));
        msg.extend(body.as_object().unwrap().clone());
        if let Some(fields) = requests.as_array_mut() {
            for field in fields {
                let intent = field.as_object_mut().unwrap().values_mut().next().unwrap();
                if intent["checks"].is_null() {
                    intent["checks"] = json!({"evidence":[],"uncertain":[]});
                }
            }
            self.providers().intake = Some(json!({"requests":requests}));
        }
        self.post(update).await.expect("missing reply")
    }

    pub async fn press(&mut self, actor: &str, card: &Card, label: &str) -> Card {
        self.tap(actor, card, label)
            .await
            .unwrap_or_else(|| panic!("no response to {label}"))
    }

    pub async fn tap(&mut self, actor: &str, card: &Card, label: &str) -> Option<Card> {
        self.post(tap(self.update + 1, actor, &card.button(label))).await
    }

    async fn enqueue(&mut self, update: Value) {
        self.update += 1;
        let response = self
            .client
            .post(&self.webhook)
            .header(HEADER, SECRET)
            .header(CONTENT_TYPE, "application/json")
            .body(update.to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(self.number("SELECT max(update_id) FROM inbox").await, self.update);
    }

    pub async fn interrupted_start(&mut self) {
        let worker = &mut self.services.as_mut().unwrap()[1].0;
        worker.kill().unwrap();
        worker.wait().unwrap();
        self.enqueue(message(self.update + 1, "b", "/start")).await;
        self.services = None;
        let expired = self
            .db
            .query("UPDATE inbox SET state='leased', attempts=1, lease_until=0 WHERE state='new'")
            .update()
            .await
            .unwrap();
        assert_eq!(expired, 1);
    }

    async fn post(&mut self, update: Value) -> Option<Card> {
        let before = self.providers().cards.len();
        self.enqueue(update).await;
        let until = Instant::now() + Duration::from_secs(45);
        while self
            .number(
                "SELECT (SELECT count(*) FROM inbox WHERE state!='done') +
                (SELECT count(*) FROM effects WHERE state IN ('new','leased','sending'))",
            )
            .await
            != 0
        {
            for service in self.services.as_mut().unwrap() {
                service.running();
            }
            assert!(!self.provider.is_finished(), "loopback provider exited");
            assert!(Instant::now() < until, "worker did not drain update {}", self.update);
            sleep(Duration::from_millis(50)).await;
        }
        let provider = self.providers();
        assert!(
            provider.intake.is_none(),
            "missing extraction on update {}",
            self.update
        );
        assert!(
            provider.script.is_empty(),
            "incomplete Pi turn on update {}",
            self.update
        );
        provider.cards[before..].last().cloned()
    }

    pub async fn tick(&self, sent: usize) -> Option<Card> {
        let before = self.providers().cards.len();
        let mut command = tokio::process::Command::from(self.command());
        let output = command.arg("huisie:tick").kill_on_drop(true).output().await.unwrap();
        assert!(output.status.success(), "tick failed");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .any(|line| line == format!("huisie role=tick build={BUILD}"))
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            format!("delivered={sent}")
        );
        let provider = self.providers();
        assert_eq!(provider.cards.len() - before, sent);
        provider.cards.get(before).cloned()
    }
}
