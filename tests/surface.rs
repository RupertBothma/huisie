use laravel::db;
use laravel::testing::prelude::*;

#[laravel::test]
async fn only_telegram(app: Application) {
    for path in [
        "/",
        "/up",
        "/api/version",
        "/broadcasting/auth",
        "/_workflow/resume",
        "/robots.txt",
        "/favicon.ico",
        "/api/telegram",
    ] {
        app.get(path).await.assert_not_found();
    }

    app.post("/broadcasting/auth").await.assert_not_found();
    app.post("/_workflow/resume").await.assert_not_found();
    app.post("/api/telegram").await.assert_forbidden();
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
