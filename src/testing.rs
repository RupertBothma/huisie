use laravel::Application;
use laravel::foundation::ApplicationBuilder;

/// Create a fresh application for tests, reading `.env.testing` or `.env` with the overrides below.
pub fn create() -> Application {
    configure().create()
}

pub fn configure() -> ApplicationBuilder {
    isolated().refresh_database()
}

/// Separate database for tests which require committed writes.
pub fn isolated() -> ApplicationBuilder {
    crate::configure().for_testing(env!("CARGO_MANIFEST_DIR")).with_envs([
        ("APP_ENV", "testing"),
        ("APP_DEBUG", "true"),
        ("BCRYPT_ROUNDS", "4"),
        ("BROADCAST_CONNECTION", "discard"),
        ("CACHE_STORE", "memory"),
        ("DB_CONNECTION", "sqlite"),
        ("DB_WRITE_URL", ""),
        ("DB_READ_HOSTS", ""),
        ("HUISIE_HOME", "false"),
        ("HUISIE_PLAYGROUND", "false"),
        ("HUISIE_DEMO_CLIENT_ID", ""),
        ("WORKOS_API_KEY", ""),
        ("SESSION_DOMAIN", ""),
        ("WORKOS_CLIENT_ID", ""),
        ("HUISIE_EMAIL_A", ""),
        ("HUISIE_EMAIL_B", ""),
        ("HUISIE_TEST_WORKOS_PORT", ""),
        ("HUISIE_NAME_A", ""),
        ("HUISIE_NAME_B", ""),
        ("HUISIE_DEMO_BOT_ADMIN", "false"),
        ("TELEGRAM_CHAT_ID", ""),
        ("TELEGRAM_BOT_USERNAME", ""),
        ("PARTNER_A_ID", ""),
        ("PARTNER_B_ID", ""),
        ("TELEGRAM_BOT_TOKEN", ""),
        ("TELEGRAM_WEBHOOK_SECRET", ""),
        ("HUISIE_FICTIONAL_DATABASE_URL", ""),
        ("HUISIE_DEMO_OFFSET_SECONDS", ""),
        ("HUISIE_SPRITE", "false"),
        ("OPENAI_BASE_URL", ""),
        ("OPENAI_API_KEY", ""),
        ("HUISIE_PHOTO_DIR", ""),
        ("GOOGLE_CALENDAR_ID", ""),
        ("GOOGLE_APPLICATION_CREDENTIALS", ""),
        ("HUISIE_TEST_TELEGRAM_PORT", ""),
        ("DATABASE_URL", "sqlite://storage/app/test.sqlite?mode=rwc"),
        ("FEATURE_STORE", "memory"),
        ("INERTIA_SSR", "false"),
        ("MAIL_MAILER", "log"),
        ("OTEL_SDK_DISABLED", "true"),
        ("QUEUE_CONNECTION", "sync"),
        ("SEARCH_ENGINE", "database"),
        ("SESSION_DRIVER", "memory"),
        ("SMS_SENDER", "log"),
        ("WORKFLOW_STORE", "memory"),
    ])
}
