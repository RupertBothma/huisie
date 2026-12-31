use laravel::db;
use laravel::testing::prelude::*;

#[laravel::test]
async fn only_the_household_surfaces(app: Application) {
    for path in [
        "/",
        "/up",
        "/api/version",
        "/broadcasting/auth",
        "/_workflow/resume",
        "/robots.txt",
        "/favicon.ico",
        "/build/manifest.json",
        "/build/assets/plan.js.map",
        "/plan/export",
        "/plan/icon-128.png",
        "/plan/manifest.json",
        "/api/telegram",
    ] {
        app.get(path).await.assert_not_found();
    }

    app.get("/plan")
        .await
        .assert_ok()
        .assert_header("cache-control", "private, no-store")
        .assert_header("x-frame-options", "DENY")
        .assert_inertia()
        .component("Plan")
        .has("configured")
        .missing("ledger")
        .missing("names")
        .missing("partner");
    app.get("/plan/household").await.assert_status(401);
    app.post("/broadcasting/auth").await.assert_not_found();
    app.post("/_workflow/resume").await.assert_not_found();
    app.post("/api/telegram").await.assert_forbidden();
}

#[laravel::test]
async fn phone_shortcuts_open_only_the_public_sign_in_page(app: Application) {
    let response = app.get("/plan/manifest.webmanifest").await;
    response
        .assert_ok()
        .assert_header("content-type", "application/manifest+json");
    let manifest = response.json();
    assert_eq!(manifest["name"], "Huisie");
    assert_eq!(manifest["start_url"], "/plan");
    assert_eq!(manifest["scope"], "/");
    assert_eq!(manifest["id"], "/plan");
    assert_eq!(manifest["display"], "standalone");
    for (i, size) in [192, 512].into_iter().enumerate() {
        let icon = &manifest["icons"][i];
        assert_eq!(icon["sizes"], format!("{size}x{size}"));
        assert_eq!(icon["src"], format!("/plan/icon-{size}.png"));
        app.get(icon["src"].as_str().unwrap())
            .await
            .assert_ok()
            .assert_header("content-type", "image/png");
    }
    app.get("/plan/icon-180.png")
        .await
        .assert_ok()
        .assert_header("content-type", "image/png");
    app.post("/plan/manifest.webmanifest").await.assert_not_found();
    app.get("/plan/household").await.assert_status(401);
}

#[laravel::test]
async fn fts5_available(_app: Application) -> laravel::Result<()> {
    assert_eq!(db::query!("PRAGMA foreign_keys").scalar::<i64>().await?, Some(1));
    assert_eq!(db::query!("PRAGMA busy_timeout").scalar::<i64>().await?, Some(5_000));

    db::query!("CREATE VIRTUAL TABLE temp.search_probe USING fts5(body)")
        .statement()
        .await?;
    let body = "suurdeegbrood bread";
    db::query!("INSERT INTO search_probe (body) VALUES ({body})")
        .insert()
        .await?;
    let term = "bread";
    let hits = db::query!("SELECT count(*) FROM search_probe WHERE search_probe MATCH {term}")
        .scalar::<i64>()
        .await?;
    assert_eq!(hits, Some(1_i64));
    Ok(())
}
