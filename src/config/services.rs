use laravel::config::{
    Config, Env, Section,
    ai::{Ai, OpenAi},
};
use laravel::http::client;
use laravel::time::ToSpan;

#[derive(Debug, Clone, Section)]
pub struct Sentry {
    #[env("SENTRY_DSN")]
    pub dsn: Option<String>,
}

pub struct Huisie {
    pub(crate) playground: Option<std::sync::Arc<crate::household::playground::Rooms>>,
    pub(crate) home: Option<Home>,
    pub(crate) authkit: Option<AuthKit>,
    pub fictional: bool,
    pub demo_offset_seconds: Option<i64>,
    pub telegram: Option<Telegram>,
    pub(crate) deepgram: Option<Deepgram>,
    pub(crate) pi: Option<Pi>,
    pub(crate) calendar: Option<GoogleCalendar>,
    pub(crate) photo_dir: Option<std::path::PathBuf>,
    pub(crate) sprite_path: Option<String>,
    pub(crate) openai_gateway: Option<String>,
    openai_placeholder: bool,
    testing: bool,
    test_port: Option<u16>,
}

pub(crate) struct Home {
    pub agent: bool,
    pub transferred: bool,
    pub names: [String; 2],
    secure: bool,
    integrations_valid: bool,
}

pub(crate) struct AuthKit {
    pub client: workos::Client,
    pub emails: [String; 2],
    pub password: String,
    pub origin: String,
}

impl AuthKit {
    fn from_env(config: &Config, env: &Env, testing: bool, playground: bool) -> Option<Self> {
        use sha2::{Digest, Sha256};
        let id = env.get::<String>(if playground {
            "HUISIE_DEMO_CLIENT_ID"
        } else {
            "WORKOS_CLIENT_ID"
        })?;
        let emails = if playground {
            [String::new(), String::new()]
        } else {
            [
                env.get::<String>("HUISIE_EMAIL_A")?,
                env.get::<String>("HUISIE_EMAIL_B")?,
            ]
        };
        let key = config.app.key.as_deref()?;
        let origin = client::reqwest::Url::parse(&config.app.url).ok()?;
        if !id.strip_prefix("client_").is_some_and(safe_token)
            || (!playground
                && (emails[0].eq_ignore_ascii_case(&emails[1])
                    || emails.iter().any(|email| {
                        email.len() > 254
                            || !email.bytes().all(|b| b.is_ascii_graphic())
                            || !email.split_once('@').is_some_and(|(local, domain)| {
                                !local.is_empty()
                                    && !domain.contains('@')
                                    && domain.contains('.')
                                    && !domain.starts_with('.')
                                    && !domain.ends_with('.')
                            })
                    })))
            || key.len() < 32
            || !(origin.scheme() == "https"
                || (origin.scheme() == "http" && matches!(origin.host_str(), Some("localhost" | "127.0.0.1"))))
            || !origin.username().is_empty()
            || origin.password().is_some()
            || origin.path() != "/"
            || origin.query().is_some()
            || origin.fragment().is_some()
        {
            return None;
        }
        let http = client::reqwest::Client::builder()
            .no_proxy()
            .redirect(client::reqwest::redirect::Policy::none())
            .retry(client::reqwest::retry::never())
            .timeout(std::time::Duration::from_secs(8))
            .build()
            .ok()?;
        let mut builder = workos::Client::builder()
            .transport(std::sync::Arc::new(workos::transport::ReqwestTransport::from_client(
                http,
            )))
            .client_id(&id)
            .max_retries(0);
        if testing && let Some(port @ 1..) = env.get::<u16>("HUISIE_TEST_WORKOS_PORT") {
            builder = builder.base_url(format!("http://127.0.0.1:{port}"));
        }
        use std::fmt::Write;
        let mut password = String::with_capacity(64);
        for byte in Sha256::digest(format!("huisie.workos.session:{id}:{key}")) {
            write!(password, "{byte:02x}").expect("writing to a string");
        }
        Some(Self {
            client: builder.build(),
            emails,
            password,
            origin: origin.origin().ascii_serialization(),
        })
    }
}

pub(crate) struct Pi {
    pub provider: String,
    pub model: String,
    pub path: std::path::PathBuf,
    pub key: Option<String>,
    pub port: Option<u16>,
}

impl Pi {
    fn from_env(env: &Env, testing: bool, fictional: bool, port: Option<u16>) -> Option<Self> {
        let provider = env.get::<String>("PI_PROVIDER")?;
        let model = env.get::<String>("PI_MODEL")?;
        let key = match (testing, provider.as_str(), port) {
            (true, "fixture", Some(1..)) if fictional && model == "probe" => None,
            (false, "openai", None) if safe_token(&model.replace('.', "_")) && !model.starts_with('-') => {
                Some(env.get("OPENAI_API_KEY")?)
            }
            _ => return None,
        };
        let path = std::env::split_paths(&env.get::<String>("PATH")?)
            .find(|dir| dir.is_absolute() && dir.join("node").is_file())?;
        Some(Self {
            provider,
            model,
            path,
            key,
            port,
        })
    }
}

pub(crate) struct GoogleCalendar {
    pub id: String,
    pub endpoint: String,
    pub account: Option<gcp_auth::CustomServiceAccount>,
    pub client: client::Client,
}

pub(crate) struct Deepgram {
    pub client: client::Client,
    pub base: String,
    pub key: Option<String>,
}

pub struct Telegram {
    pub chat_id: i64,
    pub a: i64,
    pub b: i64,
    pub bot_id: i64,
    pub username: Option<String>,
    pub(crate) demo_admin: bool,
    pub(crate) client: client::Client,
    pub(crate) secret: String,
    pub(crate) endpoint: String,
    pub(crate) files: String,
}

pub(crate) fn configure(config: &mut Config, env: &Env) {
    let mode = env.get::<String>("APP_ENV");
    let testing = mode.as_deref() == Some("testing");
    let fictional = (testing || mode.as_deref() == Some("demo"))
        && config.database.default == "sqlite"
        && env.get::<String>("DB_WRITE_URL").is_none()
        && env.get::<String>("DB_READ_HOSTS").is_none()
        && env
            .get::<String>("HUISIE_FICTIONAL_DATABASE_URL")
            .is_some_and(|url| url.starts_with("sqlite://") && Some(url) == env.get("DATABASE_URL"));
    let sprite = env.get::<bool>("HUISIE_SPRITE") == Some(true);
    let test_port = env.get("HUISIE_TEST_TELEGRAM_PORT");
    let deepgram = if let Some(port) = test_port {
        let base = format!("http://127.0.0.1:{port}");
        let mut ai = Ai::from_env(env);
        ai.default = "openai".into();
        ai.add_provider(
            "openai",
            OpenAi::with_api_key("fixture")
                .base_url(format!("{base}/v1"))
                .default_model(env.get::<String>("OPENAI_MODEL").unwrap_or_else(|| "fixture".into())),
        );
        config.set(ai);
        Some(Deepgram {
            base,
            key: None,
            client: private_client(),
        })
    } else if let Some(base) = env.get::<String>("DEEPGRAM_GATEWAY_BASE_URL") {
        let internal = sprite
            && base
                .trim_end_matches('/')
                .strip_prefix("http://sprite.internal/v1/gateway/deepgram/")
                .is_some_and(safe_token);
        client::reqwest::Url::parse(&base)
            .ok()
            .filter(|url| {
                (url.scheme() == "https" || internal)
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
            })
            .map(|_| Deepgram {
                base,
                key: None,
                client: private_client(),
            })
    } else {
        env.get::<String>("DEEPGRAM_API_KEY").map(|key| Deepgram {
            client: private_client(),
            base: "https://api.deepgram.com".into(),
            key: Some(key),
        })
    };
    let calendar = GoogleCalendar::from_env(config, env, testing, test_port);
    let telegram = Telegram::from_env(env, test_port);
    let playground = env.get::<bool>("HUISIE_PLAYGROUND") == Some(true);
    let agent = playground || env.get::<bool>("HUISIE_HOME_AGENT") == Some(true);
    let transferred = env.get::<bool>("HUISIE_HOME_TRANSFER") == Some(true);
    let private_home = env.get::<bool>("HUISIE_HOME").unwrap_or(false);
    let home = (private_home || playground).then(|| Home {
        agent,
        transferred,
        names: [
            env.get("HUISIE_NAME_A").unwrap_or_else(|| "Partner A".to_owned()),
            env.get("HUISIE_NAME_B").unwrap_or_else(|| "Partner B".to_owned()),
        ],
        secure: if playground {
            fictional
                && !private_home
                && !transferred
                && telegram.is_none()
                && calendar.is_none()
                && env.get::<String>("WORKOS_CLIENT_ID").is_none()
                && env.get::<String>("HUISIE_EMAIL_A").is_none()
                && env.get::<String>("HUISIE_EMAIL_B").is_none()
                && env.get::<String>("SESSION_DOMAIN").is_none()
                && env.get::<String>("WORKOS_API_KEY").is_none()
                && env.get::<String>("SESSION_DRIVER").as_deref() == Some("memory")
                && (testing
                    || (env.get::<bool>("APP_DEBUG") == Some(false)
                        && env.get::<bool>("SESSION_SECURE_COOKIE") == Some(true)
                        && env.get::<bool>("SESSION_ENCRYPT") == Some(true)
                        && env.get::<i64>("SESSION_LIFETIME") == Some(30)
                        && env.get::<bool>("SESSION_EXPIRE_ON_CLOSE") == Some(true)
                        && config.app.url.starts_with("https://huisie-demo-")
                        && config.app.url.ends_with(".sprites.app")
                        && sprite
                        && env.get::<String>("SPRITE_NAME").as_deref() == Some("huisie-demo")))
        } else {
            !fictional
                && (!agent || telegram.is_some())
                && (testing || (!agent && !transferred) || sprite)
                && env.get::<String>("HUISIE_FICTIONAL_DATABASE_URL").is_none()
                && env.get::<bool>("HUISIE_DEMO_BOT_ADMIN") != Some(true)
                && (testing
                    || (mode.as_deref() == Some("production")
                        && env.get::<bool>("APP_DEBUG") == Some(false)
                        && env
                            .get::<String>("APP_URL")
                            .and_then(|url| client::reqwest::Url::parse(&url).ok())
                            .is_some_and(|url| {
                                url.scheme() == "https"
                                    && url.username().is_empty()
                                    && url.password().is_none()
                                    && url
                                        .host_str()
                                        .is_some_and(|host| !sprite || host.ends_with(".sprites.app"))
                                    && url.path() == "/"
                                    && url.query().is_none()
                                    && url.fragment().is_none()
                            })
                        && env.get::<String>("SESSION_DRIVER").as_deref() == Some("database")
                        && env.get::<String>("SESSION_DOMAIN").is_none()
                        && env.get::<bool>("SESSION_ENCRYPT") == Some(true)
                        && env.get::<bool>("SESSION_SECURE_COOKIE") == Some(true)
                        && (1..=120).contains(&env.get::<i64>("SESSION_LIFETIME").unwrap_or(120))
                        && config.database.default == "sqlite"))
        },
        integrations_valid: (telegram
            .as_ref()
            .is_some_and(|tg| tg.username.as_deref().is_some_and(safe_token) && (testing || tg.secret.len() >= 32))
            || [
                "TELEGRAM_BOT_TOKEN",
                "TELEGRAM_CHAT_ID",
                "PARTNER_A_ID",
                "PARTNER_B_ID",
                "TELEGRAM_WEBHOOK_SECRET",
                "TELEGRAM_BOT_USERNAME",
            ]
            .iter()
            .all(|key| env.get::<String>(key).is_none()))
            && (calendar.is_some()
                || (env.get::<String>("GOOGLE_CALENDAR_ID").is_none()
                    && env.get::<String>("GOOGLE_APPLICATION_CREDENTIALS").is_none())),
    });
    let private = home.is_some();
    config.set(Huisie {
        playground: playground.then(Default::default),
        home,
        authkit: AuthKit::from_env(config, env, testing, playground),
        calendar,
        pi: if private {
            None
        } else {
            Pi::from_env(env, testing, fictional, test_port)
        },
        fictional,
        testing,
        test_port,
        deepgram: if private && !agent { None } else { deepgram },
        photo_dir: if private { None } else { env.get("HUISIE_PHOTO_DIR") },
        sprite_path: sprite.then(|| env.get("PATH").unwrap_or_else(|| "/usr/local/bin:/usr/bin:/bin".into())),
        openai_gateway: env.get::<String>("OPENAI_BASE_URL").filter(|base| !base.is_empty()),
        openai_placeholder: env.get::<String>("OPENAI_API_KEY").as_deref() == Some("sprites"),
        demo_offset_seconds: env.get("HUISIE_DEMO_OFFSET_SECONDS"),
        telegram,
    });
}

impl Huisie {
    pub(crate) fn validate(&self) -> laravel::Result<()> {
        if let Some(home) = &self.home
            && (!home.secure
                || !home.integrations_valid
                || (self.authkit.is_none() && self.playground.is_none())
                || !crate::household::valid_names(&home.names[0], &home.names[1]))
        {
            return Err(laravel::Error::msg(
                "Check private household configuration, WorkOS, integrations and session settings",
            ));
        }
        let rehearsal = self.fictional
            && if self.testing {
                self.test_port.is_some()
            } else {
                self.sprite_path.is_some()
            };
        if self.telegram.as_ref().is_some_and(|tg| tg.demo_admin) && !rehearsal {
            return Err(laravel::Error::msg(
                "An admin bot requires the fictional Sprite rehearsal or a test fixture",
            ));
        }
        if self.openai_gateway.is_some() != self.openai_placeholder
            || self.openai_gateway.as_deref().is_some_and(|url| {
                self.sprite_path.is_none()
                    || !url
                        .strip_prefix("http://sprite.internal/v1/gateway/openai/")
                        .and_then(|path| path.strip_suffix("/v1"))
                        .is_some_and(safe_token)
            })
        {
            return Err(laravel::Error::msg("Check the Sprite OpenAI gateway and placeholder"));
        }
        if let Some(offset) = self.demo_offset_seconds {
            if !self.fictional {
                return Err(laravel::Error::msg(
                    "Demo time requires a designated fictional database in demo or testing",
                ));
            }
            laravel::now()
                .timestamp()
                .as_second()
                .checked_add(offset)
                .and_then(|seconds| laravel::time::Timestamp::from_second(seconds).ok())
                .ok_or_else(|| laravel::Error::msg("Demo time is out of range"))?;
        }
        if self.test_port.is_some()
            && (!self.testing || (!self.fictional && self.home.is_none()) || self.test_port == Some(0))
        {
            return Err(laravel::Error::msg(
                "The Telegram fixture requires a test port and a designated test database",
            ));
        }
        Ok(())
    }
}

fn safe_token(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

impl Telegram {
    fn from_env(env: &Env, port: Option<u16>) -> Option<Self> {
        let chat_id = env.get("TELEGRAM_CHAT_ID")?;
        let a = env.get("PARTNER_A_ID")?;
        let b = env.get("PARTNER_B_ID")?;
        let token = env.get::<String>("TELEGRAM_BOT_TOKEN")?;
        let secret = env.get::<String>("TELEGRAM_WEBHOOK_SECRET")?;
        let (prefix, suffix) = token.split_once(':')?;
        let bot_id = prefix.parse::<i64>().ok()?;
        if chat_id >= 0
            || a <= 0
            || b <= 0
            || a == b
            || bot_id <= 0
            || [a, b].contains(&bot_id)
            || !safe_token(suffix)
            || !safe_token(&secret)
            || secret.len() > 256
        {
            return None;
        }
        let base = match port {
            Some(port) => format!("http://127.0.0.1:{port}"),
            None => "https://api.telegram.org".to_owned(),
        };
        let username = env.get("TELEGRAM_BOT_USERNAME");
        Some(Self {
            chat_id,
            a,
            b,
            bot_id,
            username,
            demo_admin: env.get::<bool>("HUISIE_DEMO_BOT_ADMIN") == Some(true),
            client: private_client(),
            secret,
            endpoint: format!("{base}/bot{token}"),
            files: format!("{base}/file/bot{token}"),
        })
    }
}

pub(crate) fn private_client() -> client::Client {
    client::Client::new()
        .configure_transport(|builder| {
            builder
                .no_proxy()
                .redirect(client::reqwest::redirect::Policy::none())
                .retry(client::reqwest::retry::never())
        })
        .timeout(5.seconds())
}

impl GoogleCalendar {
    fn from_env(config: &Config, env: &Env, testing: bool, port: Option<u16>) -> Option<Self> {
        let id = env.get::<String>("GOOGLE_CALENDAR_ID")?;
        if id.is_empty()
            || matches!(id.as_str(), "." | ".." | "primary")
            || !id.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.@+".contains(&c))
        {
            return None;
        }
        let (base, account) = if testing {
            (format!("http://127.0.0.1:{}", port?), None)
        } else {
            let path = env.get::<std::path::PathBuf>("GOOGLE_APPLICATION_CREDENTIALS")?;
            if !path.is_absolute()
                || !path.is_file()
                || path
                    .canonicalize()
                    .ok()?
                    .starts_with(config.app.base_path.canonicalize().ok()?)
            {
                return None;
            }
            let credentials = std::fs::read_to_string(path).ok()?;
            let key: serde_json::Value = serde_json::from_str(&credentials).ok()?;
            if key["type"] != "service_account" || key["token_uri"] != "https://oauth2.googleapis.com/token" {
                return None;
            }
            // The OAuth client can log the account identity during setup.
            let account = tracing::dispatcher::with_default(&tracing::Dispatch::none(), || {
                gcp_auth::CustomServiceAccount::from_json(&credentials).ok()
            })?;
            ("https://www.googleapis.com".to_owned(), Some(account))
        };
        Some(Self {
            endpoint: format!("{base}/calendar/v3/calendars/{id}/events"),
            id,
            account,
            client: private_client(),
        })
    }
}
