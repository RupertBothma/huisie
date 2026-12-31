use crate::household::{access, planning::board};
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde_json::{Value, json};

pub async fn show(session: Session) -> laravel::Result<Page> {
    let config = laravel::config();
    let settings = config.section::<crate::config::services::Huisie>();
    let home = settings.home.is_some();
    let playground = settings.playground.is_some();
    let configured = playground || (settings.authkit.is_some() && (home || settings.telegram.is_some()));
    let login_error = session.pull::<String>("login_error");
    let rehearsal = settings.fictional;
    let remaining = if playground {
        Some(crate::household::playground::expires().await? - crate::household::wall_now())
    } else {
        None
    };
    Ok(inertia::render(
        "Plan",
        props! {configured, home, rehearsal, login_error, playground, remaining},
    )
    .encrypt_history(true))
}

pub mod logins {
    use super::*;

    #[laravel::query]
    pub struct Start {
        enroll: Option<bool>,
        target: Option<String>,
    }

    pub async fn create(session: Session, Query(start): Query<Start>) -> laravel::Result<Redirect> {
        let config = laravel::config();
        let settings = config.section::<crate::config::services::Huisie>();
        if settings.playground.is_some() && !access::demo_ready(settings).await {
            session.flash(
                "login_error",
                "WorkOS sign-in is unavailable. You can still chat as a guest.",
            );
            return Ok(Redirect::to("/"));
        }
        Ok(Redirect::to(access::begin(
            &session,
            start.enroll.unwrap_or_default(),
            start.target,
        )?))
    }

    #[laravel::query]
    pub struct Callback {
        state: Option<String>,
        code: Option<String>,
        error: Option<String>,
    }

    pub async fn store(session: Session, Query(callback): Query<Callback>) -> laravel::Result<Redirect> {
        let next = Box::pin(access::complete(
            &session,
            callback.state,
            callback.code,
            callback.error,
        ))
        .await?;
        Ok(Redirect::to(next).status(303))
    }
}

pub mod sessions {
    use super::*;
    pub async fn destroy(session: Session) -> laravel::Result<Json<Value>> {
        Ok(Json(json!({"logout":access::sign_out(&session, false).await?})))
    }
}

pub mod all_sessions {
    use super::*;
    pub async fn destroy(session: Session) -> laravel::Result<Json<Value>> {
        Ok(Json(json!({"logout":access::sign_out(&session, true).await?})))
    }
}

pub mod household {
    use super::*;

    #[laravel::input]
    #[validate(anyone)]
    pub struct Names {
        #[validate(required, max_length(32))]
        a: String,
        #[validate(required, max_length(32))]
        b: String,
        #[validate(required, min_value(0))]
        version: i64,
    }

    pub async fn show(session: Session) -> laravel::Result<Json<Value>> {
        let scope = Box::pin(access::partner(&session)).await?;
        Ok(Json(Box::pin(board::view(&scope)).await?))
    }

    pub async fn update(session: Session, Valid(input): Valid<Names>) -> laravel::Result<Json<Value>> {
        let scope = Box::pin(access::partner(&session)).await?;
        scope.rename(&input.a, &input.b, input.version).await?;
        Ok(Json(Box::pin(board::view(&scope)).await?))
    }
}

pub mod previews {
    use super::*;
    #[laravel::input]
    #[validate(anyone)]
    pub struct Preview {
        request: Value,
    }

    pub async fn store(session: Session, Valid(input): Valid<Preview>) -> laravel::Result<Json<Value>> {
        let scope = Box::pin(access::partner(&session)).await?;
        Ok(Json(
            Box::pin(board::preview(
                &scope,
                serde_json::from_value(input.request).ok().or_abort(422)?,
            ))
            .await?,
        ))
    }
}

pub mod actions {
    use super::*;
    #[laravel::input]
    #[validate(anyone)]
    pub struct Change {
        #[validate(required, max_length(80))]
        request_id: String,
        #[validate(required, max_length(64))]
        revision: String,
        request: Value,
    }

    pub async fn store(session: Session, Valid(input): Valid<Change>) -> laravel::Result<Json<Value>> {
        let scope = Box::pin(access::partner(&session)).await?;
        Ok(Json(
            Box::pin(board::write(
                scope,
                &input.request_id,
                &input.revision,
                serde_json::from_value(input.request).ok().or_abort(422)?,
            ))
            .await?,
        ))
    }
}
