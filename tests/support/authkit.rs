use laravel::http::StatusCode;
use laravel::{
    Application,
    axum::{
        self, Json, Router,
        routing::{get, post},
    },
    foundation::ApplicationBuilder,
    testing::MakesHttpRequests,
};
use serde_json::{Value, json};
use std::sync::LazyLock;

// The fake issuer and its sessions exist only inside this test process.
static FIXTURE: LazyLock<Value> = LazyLock::new(|| {
    use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
    use jsonwebtoken::{Algorithm, EncodingKey, Header, encode, jwk::Jwk};

    let pair = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_FIXED_SIGNING).unwrap();
    let key = EncodingKey::from_ec_der(pair.to_pkcs8v1().unwrap().as_ref());
    let mut public = Jwk::from_encoding_key(&key, Algorithm::ES256).unwrap();
    public.common.key_id = Some("fixture".into());
    let mut header = Header::new(Algorithm::ES256);
    header.kid = public.common.key_id.clone();
    let token = |actor: &str, exp: i64| {
        let claims = json!({"sub":format!("user_{actor}"),"sid":format!("session_{actor}"),
                            "auth_time":1_700_000_000,"exp":exp});
        encode(&header, &claims, &key).unwrap()
    };
    json!({"jwks":{"keys":[public]}, "a":token("a",4_102_444_800), "b":token("b",4_102_444_800),
        "replacement":token("replacement",4_102_444_800), "expired":token("a",1_700_000_060)})
});

async fn exchange(Json(data): Json<Value>) -> (StatusCode, Json<Value>) {
    assert_eq!(data["client_id"], "client_fixture");
    if data.get("client_secret").is_some() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"code":"invalid_request_parameters","errors":[{"code":"client_secret_string_required"}]})),
        );
    }
    let code = if data["grant_type"] == "refresh_token" {
        match data["refresh_token"].as_str().unwrap() {
            "refresh_a" => "a",
            "revoked" => "rejected",
            "switched" => "b",
            "unavailable" => return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({}))),
            _ => panic!("unexpected fixture refresh"),
        }
    } else {
        assert_eq!(data["grant_type"], "authorization_code");
        assert!(data["code_verifier"].as_str().is_some_and(|s| s.len() >= 43));
        data["code"].as_str().unwrap()
    };
    if code == "rejected" {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid_grant","error_description":"private"})),
        );
    }
    if code == "malformed" {
        return (StatusCode::OK, Json(json!({"malformed":"private"})));
    }
    let subject = match code {
        "b" => "b",
        "replacement" => "replacement",
        _ => "a",
    };
    let email = match code {
        "b" | "swap" => "b@example.test",
        "other" => "other@example.test",
        _ => "A@example.test",
    };
    let mut response = json!({
        "user":{"id":format!("user_{subject}"),"object":"user","email":email,
            "created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z","email_verified":code!="unverified"},
        "authentication_method":match code {
            "password"=>"Password","otp"=>"MagicAuth","social"=>"GoogleOAuth","missing"=>"",
            _=>"Passkey"
        },
        "access_token":FIXTURE[subject],"refresh_token":format!("refresh_{subject}")
    });
    if matches!(code, "revoked" | "switched" | "unavailable") {
        response["refresh_token"] = json!(code);
    }
    if code == "mismatch" {
        response["access_token"] = FIXTURE["b"].clone();
    }
    if code == "invalid" {
        response["access_token"] = json!("invalid");
    }
    if code == "impersonated" {
        response["impersonator"] = json!({"email":"admin@example.test","reason":"support"});
    }
    (StatusCode::OK, Json(response))
}

static PORT: LazyLock<u16> = LazyLock::new(|| {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let router = Router::new()
                    .route("/sso/jwks/client_fixture", get(async || Json(FIXTURE["jwks"].clone())))
                    .route("/user_management/authenticate", post(exchange));
                axum::serve(tokio::net::TcpListener::from_std(listener).unwrap(), router)
                    .await
                    .unwrap();
            })
    });
    port
});

pub fn configure(builder: ApplicationBuilder) -> ApplicationBuilder {
    builder
        .with_envs([
            ("APP_URL", "https://home.example.test"),
            ("APP_KEY", "01234567890123456789012345678901"),
            ("WORKOS_CLIENT_ID", "client_fixture"),
            ("HUISIE_EMAIL_A", "a@example.test"),
            ("HUISIE_EMAIL_B", "b@example.test"),
        ])
        .with_env("HUISIE_TEST_WORKOS_PORT", PORT.to_string())
}

pub fn expire_access_token(session: &mut Value) {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    let mut password = String::new();
    for byte in Sha256::digest("huisie.workos.session:client_fixture:01234567890123456789012345678901") {
        write!(password, "{byte:02x}").unwrap();
    }
    let sealed = &mut session["workos"]["sealed"];
    let mut data = workos::unseal_session(sealed.as_str().unwrap(), &password).unwrap();
    data.access_token = FIXTURE["expired"].as_str().unwrap().to_string().into();
    *sealed = json!(workos::seal_session(&data, &password).unwrap());
}

pub fn attempt() -> Value {
    json!({"workos_attempt":{"state":"valid","verifier":"v".repeat(43),"target":"","until":app::household::wall_now()+600}})
}

pub async fn session(app: &Application, actor: &str) -> Value {
    use laravel::time::ToSpan;
    laravel::cache::remember(&format!("test-passkey-{actor}"), 2.hours(), async || {
        let response = app
            .get(format!("/auth/workos/callback?state=valid&code={actor}"))
            .with_session(attempt())
            .await;
        response.assert_redirect_to("/plan").assert_session_present("workos");
        Ok(json!({"workos":response.session("workos").unwrap()}))
    })
    .await
    .unwrap()
}
