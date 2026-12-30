pub mod support;

use app::household::{amsterdam_now, wall_now};
use laravel::time::{Dates, Timestamp, civil::Weekday};
use serde_json::Value;
use support::cases;

const TEST_DB: &str = "sqlite://:memory:";

fn clock_app() -> laravel::foundation::ApplicationBuilder {
    app::configure().for_testing(env!("CARGO_MANIFEST_DIR")).with_envs([
        ("DB_CONNECTION", "sqlite"),
        ("DATABASE_URL", TEST_DB),
        ("DB_WRITE_URL", ""),
        ("DB_READ_HOSTS", ""),
        ("HUISIE_FICTIONAL_DATABASE_URL", TEST_DB),
        ("HUISIE_TEST_TELEGRAM_PORT", ""),
        ("OPENAI_BASE_URL", ""),
        ("OPENAI_API_KEY", ""),
        ("HUISIE_DEMO_OFFSET_SECONDS", ""),
    ])
}

fn instant(value: &Value) -> Timestamp {
    value.as_str().unwrap().parse().unwrap()
}

#[tokio::test]
async fn same_scene_different_wall_dates() -> laravel::Result<()> {
    let fixtures = cases();
    let scene = instant(&fixtures["seed"]["as_of"]);
    for wall in fixtures["clock"]["wall_anchors"].as_array().unwrap() {
        let wall = instant(wall);
        let offset = scene.as_second() - wall.as_second();
        let app = clock_app()
            .with_env("HUISIE_DEMO_OFFSET_SECONDS", offset.to_string())
            .create();
        app.travel_to(wall);
        let local = app
            .scope(async || {
                assert_eq!(wall_now(), wall.as_second());
                amsterdam_now()
            })
            .await?;
        let thursday = local
            .date()
            .nth_weekday(1, Weekday::Thursday)?
            .at(17, 0, 0, 0)
            .in_tz("Europe/Amsterdam")?;
        assert_eq!(thursday.timestamp(), instant(&fixtures["clock"]["expected_thursday"]));
        assert_eq!(local.timestamp(), scene);
        assert_eq!(local.format("%Y-%m"), fixtures["clock"]["expected_period"]);
    }
    Ok(())
}

#[tokio::test]
async fn october_and_unshifted_time() -> laravel::Result<()> {
    let fixtures = cases();
    let wall = instant(&fixtures["clock"]["wall_anchors"][0]);
    let october = instant(&fixtures["dinner"]["note"]["at"]);
    let app = clock_app()
        .with_env("APP_ENV", "demo")
        .with_env(
            "HUISIE_DEMO_OFFSET_SECONDS",
            (october.as_second() - wall.as_second()).to_string(),
        )
        .create();
    app.travel_to(wall);
    let at = app.scope(async || amsterdam_now()).await?;
    assert_eq!(at.format("%Y-%m-%d %H:%M %z"), "2026-10-10 12:00 +0200");
    let app = clock_app().with_env("APP_ENV", "local").create();
    app.travel_to(wall);
    assert_eq!(app.scope(async || amsterdam_now()).await?.timestamp(), wall);
    Ok(())
}

#[tokio::test]
async fn sprite_openai_gateway_requires_its_own_endpoint_and_placeholder() {
    let gateway = "http://sprite.internal/v1/gateway/openai/my-id_01/v1";
    for (enabled, base, key, valid) in [
        ("true", gateway, "sprites", true),
        ("false", gateway, "sprites", false),
        ("true", gateway, "sk-test", false),
        ("true", "", "sprites", false),
        (
            "true",
            "http://sprite.internal/v1/gateway/deepgram/abc/v1",
            "sprites",
            false,
        ),
        (
            "true",
            "http://sprite.internal/v1/gateway/openai/../v1",
            "sprites",
            false,
        ),
        ("true", "http://example.org/v1", "sprites", false),
        ("false", "", "sk-test", true),
    ] {
        let app = clock_app()
            .with_envs([
                ("APP_ENV", "demo"),
                ("HUISIE_SPRITE", enabled),
                ("OPENAI_BASE_URL", base),
                ("OPENAI_API_KEY", key),
            ])
            .create();
        assert_eq!(app.boot().await.is_ok(), valid);
    }
}

#[tokio::test]
async fn reject_unsafe_configuration() {
    for (mode, database, offset, port) in [
        ("local", TEST_DB, "1", ""),
        ("testing", "", "1", ""),
        ("demo", "sqlite://another.sqlite", "0", ""),
        ("testing", TEST_DB, "9223372036854775807", ""),
        ("testing", "", "", "1234"),
        ("demo", TEST_DB, "", "1234"),
    ] {
        let app = clock_app()
            .with_envs([
                ("APP_ENV", mode),
                ("HUISIE_FICTIONAL_DATABASE_URL", database),
                ("HUISIE_DEMO_OFFSET_SECONDS", offset),
                ("HUISIE_TEST_TELEGRAM_PORT", port),
            ])
            .create();
        assert!(app.boot().await.is_err(), "{mode} {offset} {port}");
    }
}
