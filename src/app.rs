use laravel::foundation::ApplicationBuilder;
use laravel::{Application, db};

use crate::config::services;
use crate::http::middleware::{HandleInertiaRequests, household_routes};
use crate::routes;

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_config(services::configure)
        .booted(|app| async move {
            let settings = app.config().section::<services::Huisie>();
            settings.validate()?;
            let database = &app.config().database;
            let Some(connection) = database.connections.get(&database.default) else {
                return Ok(());
            };
            if connection.read.is_some() || connection.write.is_some() {
                return Err(laravel::Error::msg("Huisie requires one SQLite database"));
            }
            db::transaction(async |tx| {
                if db::query!(tx, "SELECT 1 FROM sqlite_schema WHERE name='home_access'")
                    .scalar::<i64>()
                    .await?
                    .is_some()
                {
                    let count = db::query!(tx, "SELECT count(*) FROM home_access")
                        .scalar::<i64>()
                        .await?;
                    if count != Some(if settings.home.is_some() { 2 } else { 0 }) {
                        return Err(laravel::Error::msg("Private home mode does not match this database"));
                    }
                }
                // New files and upgrades from earlier releases have no designation until migration.
                if db::query!(tx, "SELECT 1 FROM sqlite_schema WHERE name='huisie_installation'")
                    .scalar::<i64>()
                    .await?
                    .is_some()
                    && db::query!(tx, "SELECT fictional FROM huisie_installation WHERE id=1")
                        .scalar::<i64>()
                        .await?
                        != Some(i64::from(settings.fictional))
                {
                    return Err(laravel::Error::msg(
                        "Database designation does not match the application mode",
                    ));
                }
                Ok(())
            })
            .await
        })
        .with_migrations(migrations())
        .with_schema(laravel::db::schema!("database/schema"))
        .with_routing(|routing, _| {
            routing.api(routes::api::routes);
            routing.web(routes::web::routes);
        })
        .with_middleware(|middleware, _| {
            middleware.prepend(household_routes);
            middleware.web(|web| {
                web.append(crate::http::middleware::guest_room);
                web.append(laravel::inertia::middleware(HandleInertiaRequests));
            });
        })
}

pub fn create() -> Application {
    configure().create()
}
