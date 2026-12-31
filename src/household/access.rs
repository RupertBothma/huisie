use super::{Scope, home, telegram, wall_now};
use crate::config::services::{AuthKit, Huisie};
use laravel::{Result, db, prelude::Session};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use workos::{
    AuthKitAuthorizationUrlParams, AuthenticateResponse, AuthenticateResponseAuthenticationMethod, SessionState,
    user_management::{AuthenticateWithCodeParams, AuthenticateWithRefreshTokenParams},
};

const RETRY: &str = "This sign-in is no longer valid. Start a new sign-in here.";
const BROWSER: &str = "Use the same browser for the whole sign-in. Keep this tab open.";
const UNAVAILABLE: &str = "Huisie couldn’t reach WorkOS. Try signing in again in a moment.";
const DENIED: &str = "Use the verified WorkOS account and passkey for this household.";

#[derive(Serialize, Deserialize)]
struct Attempt {
    state: String,
    verifier: String,
    until: i64,
    target: String,
}

#[derive(Serialize, Deserialize)]
struct Identity {
    sealed: String,
    slot: i64,
    generation: i64,
    epoch: i64,
    until: i64,
}

fn authorization(kit: &AuthKit, enroll: bool) -> Result<workos::AuthKitPkceAuthorizationUrl> {
    kit.client
        .authkit()
        .pkce_authorization_url(AuthKitAuthorizationUrlParams {
            provider: Some("authkit".into()),
            redirect_uri: format!("{}/auth/workos/callback", kit.origin),
            screen_hint: Some(if enroll { "sign-up" } else { "sign-in" }.into()),
            ..Default::default()
        })
        .map_err(|_| laravel::Error::msg("Cannot start WorkOS sign-in"))
}

pub(crate) async fn demo_ready(settings: &Huisie) -> bool {
    use laravel::{cache, http::client::reqwest::Url, time::ToSpan};
    let Some(kit) = &settings.authkit else { return false };
    // WorkOS also returns a 302 for a rejected callback. Only cache readiness, never an authorization URL.
    cache::remember("public-demo-authkit", 2.minutes(), async || {
        let probe = authorization(kit, false)?;
        let Ok(response) = crate::config::services::private_client()
            .get(&probe.url)
            .timeout(2.seconds())
            .await
        else {
            return Ok(false);
        };
        let Some(target) = response.header("location").and_then(|loc| Url::parse(loc).ok()) else {
            return Ok(false);
        };
        Ok(response.status().as_u16() == 302
            && target.scheme() == "https"
            && target.host_str().is_some_and(|host| host.ends_with(".authkit.app"))
            && target.path() == "/bootstrap"
            && target
                .query_pairs()
                .any(|(key, value)| key == "redirect_uri" && value == format!("{}/auth/workos/callback", kit.origin)))
    })
    .await
    .unwrap_or(false)
}

pub fn begin(session: &Session, enroll: bool, target: Option<String>) -> Result<String> {
    let config = laravel::config();
    let Some(kit) = &config.section::<Huisie>().authkit else {
        laravel::abort!(503);
    };
    let request = authorization(kit, enroll)?;
    let target = target
        .filter(|s| s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        .unwrap_or_default();
    session.put(
        "workos_attempt",
        Attempt {
            state: request.state,
            verifier: request.code_verifier,
            until: wall_now() + 600,
            target,
        },
    );
    // Even a valid AuthKit browser session must prompt again after local sign-out.
    Ok(format!("{}&max_age=0", request.url))
}

fn failed(session: &Session, message: &str) -> String {
    session.flash("login_error", message);
    if super::playground::enabled() {
        "/".into()
    } else {
        "/plan".into()
    }
}

async fn generation(slot: i64) -> Result<i64> {
    if !home::enabled() {
        return Ok(0);
    }
    db::query!("SELECT generation FROM home_access WHERE actor={slot}")
        .scalar()
        .await?
        .ok_or_else(|| laravel::Error::msg("Home account unavailable"))
}

impl AuthKit {
    fn seal(&self, reply: AuthenticateResponse) -> Result<String> {
        workos::seal_session(
            &workos::SessionData {
                access_token: reply.access_token,
                refresh_token: reply.refresh_token,
                user: Some(reply.user),
                impersonator: reply.impersonator,
            },
            &self.password,
        )
        .map_err(|_| laravel::Error::msg("Cannot secure WorkOS session"))
    }

    fn account<'a>(&self, state: &'a SessionState) -> Option<(i64, &'a str)> {
        let user = state.user.as_ref()?;
        if !state.authenticated || state.impersonator.is_some() || !user.email_verified {
            return None;
        }
        let index = self
            .emails
            .iter()
            .position(|email| email.eq_ignore_ascii_case(&user.email))?;
        Some((home::PARTNERS[index], &user.id))
    }

    async fn bound(&self, slot: i64, user: &str) -> Result<bool> {
        let client = self.client.client_id();
        Ok(
            db::query!("SELECT 1 FROM workos_accounts WHERE slot={slot} AND client_id={client} AND user_id={user}")
                .scalar::<i64>()
                .await?
                .is_some(),
        )
    }

    async fn logout(&self, sealed: &str) -> String {
        let path = if super::playground::enabled() { "/" } else { "/plan" };
        self.client
            .session(sealed, &self.password)
            .logout_url(Some(&format!("{}{path}", self.origin)))
            .await
            .unwrap_or_else(|_| path.into())
    }
}

pub async fn complete(
    session: &Session,
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
) -> Result<String> {
    let config = laravel::config();
    let settings = config.section::<Huisie>();
    let Some(kit) = &settings.authkit else {
        laravel::abort!(503)
    };
    let Some(attempt) = session.get::<Attempt>("workos_attempt") else {
        tracing::warn!("WorkOS callback without a pending browser session");
        return Ok(failed(session, BROWSER));
    };
    if attempt.until <= wall_now() {
        session.forget("workos_attempt");
        return Ok(failed(session, RETRY));
    }
    if !state.is_some_and(|s| bool::from(s.as_bytes().ct_eq(attempt.state.as_bytes()))) {
        tracing::warn!("WorkOS callback did not match the pending sign-in");
        return Ok(failed(
            session,
            "This sign-in doesn’t match the latest request. Use the most recent tab.",
        ));
    }
    // A callback from an older tab must not consume the current sign-in.
    session.forget("workos_attempt");
    if let Some(error) = error {
        if error == "access_denied" {
            return Ok(failed(
                session,
                "Sign-in was cancelled or declined. Try again with your household passkey.",
            ));
        }
        let reason = match error.as_str() {
            "invalid_request" | "login_required" | "server_error" | "temporarily_unavailable" => error.as_str(),
            _ => "other",
        };
        tracing::warn!(reason, "WorkOS returned an authorization error");
        return Ok(failed(
            session,
            "WorkOS couldn’t complete authorization. Try signing in again.",
        ));
    }
    let Some(code) = code.filter(|s| !s.is_empty() && s.len() <= 2048) else {
        tracing::warn!("WorkOS callback missing a usable code");
        return Ok(failed(
            session,
            "WorkOS didn’t return a sign-in code. Try again from this tab.",
        ));
    };
    // WorkOS 4.1's PKCE and session helpers send an empty client_secret, which WorkOS rejects.
    // The User Management methods omit it for both public-client grants.
    let mut params = AuthenticateWithCodeParams::new(code);
    params.code_verifier = Some(attempt.verifier.into());
    let reply = match kit.client.user_management().authenticate_with_code(params).await {
        Ok(reply) => reply,
        // Provider errors can contain credentials. Only log fixed categories and status codes.
        Err(workos::Error::Api(api)) => {
            let reason = match api.code.as_deref().unwrap_or_default() {
                "invalid_grant" if api.message == "Invalid code verifier." => "invalid_verifier",
                code @ ("invalid_grant"
                | "invalid_client"
                | "invalid_request"
                | "unauthorized_client"
                | "ip_address_required"
                | "email_verification_required"
                | "organization_selection_required"
                | "invalid_request_parameters"
                | "mfa_challenge"
                | "mfa_enrollment") => code,
                _ => "other",
            };
            tracing::warn!(status = api.status, reason, "WorkOS rejected the code exchange");
            let message = if matches!(reason, "invalid_grant" | "invalid_verifier") {
                RETRY
            } else {
                "WorkOS couldn’t accept this sign-in. Please try again later."
            };
            return Ok(failed(session, message));
        }
        Err(workos::Error::Decode(_)) => {
            tracing::warn!("WorkOS code exchange returned unreadable data");
            return Ok(failed(
                session,
                "Huisie couldn’t read the WorkOS response. Please try again later.",
            ));
        }
        Err(_) => {
            tracing::warn!("WorkOS code exchange unavailable");
            return Ok(failed(session, UNAVAILABLE));
        }
    };
    if let Some(rooms) = &settings.playground {
        rooms.leave(session);
    }
    session.invalidate()?;
    let passkey = reply.authentication_method == Some(AuthenticateResponseAuthenticationMethod::Passkey)
        && reply.impersonator.is_none();
    let sealed = kit.seal(reply)?;
    let verified = kit.client.session(&sealed, &kit.password).authenticate().await;
    if settings.playground.is_some() {
        if !verified.authenticated
            || verified.impersonator.is_some()
            || !verified.user.as_ref().is_some_and(|user| user.email_verified)
        {
            return Ok(failed(session, "Verify your email in WorkOS or try the guest demo."));
        }
        session.put("demo_workos", sealed);
        return Ok("/".into());
    }
    let Some((slot, user)) = kit.account(&verified).filter(|_| passkey) else {
        failed(session, DENIED);
        return Ok(kit.logout(&sealed).await);
    };
    let epoch = if settings.home.is_some() {
        1
    } else {
        let Some(epoch) = telegram::verify_group().await? else {
            return Ok(failed(session, "Both partners must verify the rehearsal group first."));
        };
        epoch
    };
    // A replacement WorkOS account with the same email cannot inherit a partner’s approvals.
    let client = kit.client.client_id();
    db::query!(
        "INSERT INTO workos_accounts(slot,client_id,user_id) VALUES({slot},{client},{user}) ON CONFLICT DO NOTHING"
    )
    .insert()
    .await?;
    if !kit.bound(slot, user).await? {
        failed(session, DENIED);
        return Ok(kit.logout(&sealed).await);
    }
    session.put(
        "workos",
        Identity {
            sealed,
            slot,
            generation: generation(slot).await?,
            epoch,
            until: wall_now() + 86400,
        },
    );
    Ok(if attempt.target.is_empty() {
        "/plan".into()
    } else {
        format!("/plan#{}", attempt.target)
    })
}

pub async fn partner(session: &Session) -> Result<Scope> {
    let config = laravel::config();
    let settings = config.section::<Huisie>();
    if settings.playground.is_some() {
        return super::playground::partner(session).await;
    }
    let (Some(kit), Some(mut id)) = (&settings.authkit, session.get::<Identity>("workos")) else {
        laravel::abort!(401);
    };
    if !home::PARTNERS.contains(&id.slot) || id.until <= wall_now() || id.generation != generation(id.slot).await? {
        session.invalidate()?;
        laravel::abort!(401);
    }
    let provider = kit.client.session(&id.sealed, &kit.password);
    let mut verified = provider.authenticate().await;
    if verified.needs_refresh {
        let data = workos::unseal_session(&id.sealed, &kit.password)
            .map_err(|_| laravel::Error::msg("Cannot open verified WorkOS session"))?;
        let mut params = AuthenticateWithRefreshTokenParams::new(data.refresh_token);
        if !verified.organization_id.is_empty() {
            params.organization_id = Some(verified.organization_id);
        }
        let next = match kit
            .client
            .user_management()
            .authenticate_with_refresh_token(params)
            .await
        {
            Ok(reply) => reply,
            Err(error) if matches!(error.status(), Some(400 | 401 | 403 | 422)) => {
                session.invalidate()?;
                laravel::abort!(401);
            }
            Err(_) => laravel::abort!(503),
        };
        id.sealed = kit.seal(next)?;
        verified = kit.client.session(&id.sealed, &kit.password).authenticate().await;
        session.put("workos", &id);
    }
    let account = kit.account(&verified);
    let valid = match account {
        Some((slot, user)) if slot == id.slot => kit.bound(slot, user).await?,
        _ => false,
    };
    if !valid {
        session.invalidate()?;
        laravel::abort!(401);
    }
    let (chat_id, actor_id) = if settings.home.is_some() {
        (0, id.slot)
    } else {
        let Some(tg) = &settings.telegram else {
            laravel::abort!(403)
        };
        if telegram::verify_group().await? != Some(id.epoch) {
            session.invalidate()?;
            laravel::abort!(403);
        }
        (tg.chat_id, if id.slot == 1 { tg.a } else { tg.b })
    };
    let scope = Scope {
        chat_id,
        actor_id,
        access_epoch: id.epoch,
        update_id: 0,
        inbox_attempt: None,
    };
    if !scope.is_current().await? {
        session.invalidate()?;
        laravel::abort!(403);
    }
    Ok(scope)
}

pub async fn sign_out(session: &Session, everywhere: bool) -> Result<String> {
    let config = laravel::config();
    let settings = config.section::<Huisie>();
    if let Some(rooms) = &settings.playground {
        rooms.leave(session);
        let sealed = session.pull::<String>("demo_workos");
        session.invalidate()?;
        return Ok(match (&settings.authkit, sealed) {
            (Some(kit), Some(token)) => kit.logout(&token).await,
            _ => "/".into(),
        });
    }
    if everywhere {
        if !home::enabled() {
            laravel::abort!(404)
        }
        let actor = partner(session).await?.actor_id;
        db::query!("UPDATE home_access SET generation=generation+1 WHERE actor={actor}")
            .update()
            .await?;
    }
    let identity = session.get::<Identity>("workos");
    session.invalidate()?;
    match (&laravel::config().section::<Huisie>().authkit, identity) {
        (Some(kit), Some(id)) => Ok(kit.logout(&id.sealed).await),
        _ => Ok("/plan".into()),
    }
}
