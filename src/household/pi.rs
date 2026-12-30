use super::{
    intake::Intent,
    tools::{self, ToolRequest, Turn, unavailable},
};
use crate::config::services::Huisie;
use laravel::Result;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{collections::HashSet, fs, os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::UnixListener,
    process::Command,
    time::{Instant, timeout_at},
};

const TOOLS: &str = "find_notes,read_budget,read_goals,find_slots,simulate,propose";
const FRAME: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub evidence: Vec<String>,
    pub proposals: Vec<String>,
    pub missing: Vec<String>,
}

fn object<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    // Serde also accepts positional arrays for structs. Decode directly to retain duplicate-key checks.
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err(unavailable());
    }
    serde_json::from_slice(bytes).map_err(|_| unavailable())
}

impl Plan {
    pub(super) fn sources<'a>(&'a self, turn: &'a Turn<'_>) -> impl Iterator<Item = (&'a str, &'a tools::Evidence)> {
        self.evidence
            .iter()
            .filter_map(|handle| Some((handle.as_str(), turn.evidence(handle)?)))
    }

    fn parse(turn: &Turn<'_>, text: &str) -> Result<Self> {
        let plan: Self = object(text.as_bytes())?;
        let mut seen = HashSet::new();
        if plan
            .evidence
            .iter()
            .chain(&plan.proposals)
            .chain(&plan.missing)
            .any(|r| !seen.insert(r))
            || plan.evidence.iter().any(|r| turn.evidence(r).is_none())
            || plan.proposals.iter().any(|r| turn.candidate(r).is_none())
            || plan
                .missing
                .iter()
                .any(|r| !matches!(r.as_str(), "note" | "limit" | "calendar" | "amount" | "time"))
        {
            return Err(unavailable());
        }
        Ok(plan)
    }
}

pub async fn plan(turn: &mut Turn<'_>, requests: &[Intent]) -> Result<Plan> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let config = laravel::config();
    let settings = config.section::<Huisie>();
    let pi = settings.pi.as_ref().ok_or_else(unavailable)?;
    let message = timeout_at(deadline, turn.input(requests))
        .await
        .map_err(|_| unavailable())??;
    let root = config.app.base_path.join("pi").canonicalize()?;
    // A short absolute path also fits Darwin's sockaddr_un when TMPDIR is deep.
    let dir = tempfile::Builder::new()
        .prefix("huisie-pi-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let socket = dir.path().join("tools.sock");
    let listener = UnixListener::bind(&socket)?;
    if let Some(port) = pi.port {
        let models = json!({"providers":{"fixture":{
            "api":"openai-completions","baseUrl":format!("http://127.0.0.1:{port}/v1"),
            "apiKey":"dummy","models":[{"id":"probe","name":"probe","contextWindow":32000,"maxTokens":1024}]
        }}});
        fs::write(dir.path().join("models.json"), models.to_string())?;
    } else if let Some(base) = &settings.openai_gateway {
        // Pi's built-in OpenAI provider uses models.json for its endpoint override.
        let models = json!({"providers":{"openai":{"baseUrl":base}}});
        fs::write(dir.path().join("models.json"), models.to_string())?;
    }

    let mut command = Command::new(root.join("node_modules/.bin/pi"));
    command
        .env_clear()
        .env("PATH", &pi.path)
        .env("HOME", dir.path())
        .env("HUISIE_TOOL_SOCKET", &socket)
        .current_dir(dir.path())
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .args([
            "--mode",
            "rpc",
            "--offline",
            "--no-session",
            "--no-approve",
            "--no-builtin-tools",
            "--no-mcp",
            "--no-extensions",
            "--no-context-files",
            "--no-skills",
            "--no-prompt-templates",
            "--no-themes",
            "--agent-dir",
        ])
        .arg(dir.path())
        .arg("-e")
        .arg(root.join("household.ts"))
        .args([
            "--tools",
            TOOLS,
            "--provider",
            &pi.provider,
            "--model",
            &pi.model,
            "--system-prompt",
        ])
        .arg(root.join("system.md"));
    if let Some(key) = &pi.key {
        command.env("OPENAI_API_KEY", key);
    }
    let mut child = command.spawn()?;
    let result = timeout_at(deadline, async {
        let input = child.stdin.take().ok_or_else(unavailable)?;
        let output = child.stdout.take().ok_or_else(unavailable)?;
        exchange(turn, &message, input, BufReader::new(output), listener).await
    })
    .await;
    let _ = child.start_kill();
    child.wait().await?;
    dir.close()?;
    result.map_err(|_| unavailable())?.map_err(|_| unavailable())
}

async fn send(mut writer: impl AsyncWrite + Unpin, data: Value) -> Result<()> {
    let mut bytes = serde_json::to_vec(&data)?;
    bytes.push(b'\n');
    if bytes.len() > FRAME {
        return Err(unavailable());
    }
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

async fn event(reader: &mut (impl AsyncBufRead + Unpin)) -> Result<Value> {
    let mut bytes = Vec::new();
    reader.take(1024 * 1024).read_until(b'\n', &mut bytes).await?;
    if bytes.last() != Some(&b'\n') {
        return Err(unavailable());
    }
    serde_json::from_slice(&bytes).map_err(|_| unavailable())
}

fn failed(message: &Value) -> bool {
    matches!(message["stopReason"].as_str(), Some("error" | "aborted" | "length")) || message["isError"] == true
}

fn rehearsal_summary(fictional: bool, called: &[&str]) -> Option<String> {
    if !fictional {
        return None;
    }
    let names = TOOLS
        .split(',')
        .filter(|name| called.contains(name))
        .collect::<Vec<_>>();
    (!names.is_empty()).then(|| names.join(","))
}

async fn exchange(
    turn: &mut Turn<'_>,
    message: &str,
    mut input: impl AsyncWrite + Unpin,
    mut output: impl AsyncBufRead + Unpin,
    listener: UnixListener,
) -> Result<Plan> {
    send(&mut input, json!({"id":"p","type":"prompt","message":message})).await?;
    let mut started = false;
    let mut settled = false;
    let mut called = Vec::new();
    loop {
        let e = event(&mut output).await?;
        let kind = e["type"].as_str().ok_or_else(unavailable)?;
        if e["aborted"] == true
            || e["isError"] == true
            || e["success"] == false
            || !e["error"].is_null()
            || !e["errorMessage"].is_null()
            || failed(&e["message"])
            || e["messages"]
                .as_array()
                .is_some_and(|messages| messages.iter().any(failed))
            || e["assistantMessageEvent"]["type"] == "error"
        {
            return Err(unavailable());
        }
        match kind {
            "response"
                if !started
                    && e["id"] == "p"
                    && e["command"] == "prompt"
                    && e["success"] == true
                    && e["data"]["disposition"] == "started" =>
            {
                started = true
            }
            "agent_settled" if started && !settled && e["aborted"] == false => {
                settled = true;
                send(&mut input, json!({"id":"r","type":"get_last_assistant_text"})).await?;
            }
            "response"
                if settled && e["id"] == "r" && e["command"] == "get_last_assistant_text" && e["success"] == true =>
            {
                let plan = Plan::parse(turn, e["data"]["text"].as_str().ok_or_else(unavailable)?)?;
                if let Some(summary) = rehearsal_summary(laravel::config().section::<Huisie>().fictional, &called) {
                    eprintln!("huisie pi tools={summary}");
                }
                return Ok(plan);
            }
            "tool_execution_start" if started && !settled => {
                let name = TOOLS
                    .split(',')
                    .find(|&allowed| e["toolName"] == allowed)
                    .ok_or_else(unavailable)?;
                // Validate Pi's original arguments as well as what reaches the sequential extension.
                let expected: ToolRequest = serde_json::from_value(json!({
                    "name":name,"toolCallId":e["toolCallId"],"params":e["args"]
                }))
                .map_err(|_| unavailable())?;
                let (mut client, _) = tokio::select! {
                    accepted = listener.accept() => accepted?,
                    _ = event(&mut output) => return Err(unavailable()),
                };
                let mut bytes = Vec::new();
                (&mut client).take((FRAME + 1) as u64).read_to_end(&mut bytes).await?;
                if bytes.len() > FRAME || bytes.last() != Some(&b'\n') || bytes[..bytes.len() - 1].contains(&b'\n') {
                    return Err(unavailable());
                }
                let request = object::<ToolRequest>(&bytes)?;
                if request != expected {
                    return Err(unavailable());
                }
                send(client, tools::call(turn, request).await?).await?;
                called.push(name);
            }
            "response"
            | "agent_settled"
            | "tool_execution_start"
            | "extension_error"
            | "error"
            | "abort"
            | "aborted" => return Err(unavailable()),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::household::{Scope, intake::Checks};

    #[test]
    fn rehearsal_summary_only_reports_allowed_tool_names() {
        let used = ["read_budget", "find_notes", "read_budget", "propose\narguments"];
        assert_eq!(rehearsal_summary(false, &used), None);
        assert_eq!(rehearsal_summary(true, &[]), None);
        assert_eq!(
            rehearsal_summary(true, &used).as_deref(),
            Some("find_notes,read_budget")
        );
    }

    #[test]
    fn positional_tool_envelope_is_rejected() {
        let frame = br#" ["call","read_budget",{"period":"2027-01","category":"groceries"}]"#;
        assert!(object::<ToolRequest>(frame).is_err());
    }

    #[test]
    fn object_decoding_preserves_field_validation() {
        assert!(
            object::<ToolRequest>(br#" {"toolCallId":"c","name":"read_goals","params":{"period":"2027-01"}}"#).is_ok()
        );
        assert!(object::<ToolRequest>(br#"{"toolCallId":"c","name":"read_goals","params":["2027-01"]}"#).is_err());
        assert!(
            object::<ToolRequest>(
                br#"{"toolCallId":"a","toolCallId":"b","name":"read_goals","params":{"period":"2027-01"}}"#
            )
            .is_err()
        );
        assert!(object::<Plan>(br#"{"evidence":[],"evidence":[],"proposals":[],"missing":[]}"#).is_err());
    }

    #[tokio::test]
    async fn early_end_abort_and_failed_commands_never_request_final_text() -> Result<()> {
        let app = crate::testing::configure().create();
        app.scope(async || -> Result<()> {
            let dir = tempfile::Builder::new().tempdir_in("/tmp")?;
            let intents = [Intent::Search { terms:vec!["bread".into()], checks: Checks::default() }];
            let scope = Scope { chat_id:-1, actor_id:1, access_epoch:1, update_id:1,inbox_attempt:None };
            let started = json!({"type":"response","command":"prompt","id":"p","success":true,"data":{"disposition":"started"}});
            let settled = json!({"type":"agent_settled","aborted":false});
            for sequence in [
                vec![started.clone(),json!({"type":"agent_end","willRetry":true})],
                vec![started.clone(),json!({"type":"agent_settled","aborted":true})],
                vec![started.clone(),json!({"type":"message_end","message":{"stopReason":"error"}}),settled.clone()],
                vec![started.clone(),json!({"type":"agent_end","messages":[{"stopReason":"aborted"}]}),settled.clone()],
                vec![json!({"type":"response","command":"prompt","id":"p","success":true,"data":{"disposition":"handled"}}),settled.clone()],
                vec![json!({"type":"response","command":"prompt","id":"p","success":false}),settled.clone()],
            ] {
                let mut turn = Turn::new(scope,&intents)?;
                let mut commands = Vec::new();
                let stream = sequence.iter().map(|e|format!("{e}\n")).collect::<String>();
                let path=dir.path().join("test.sock");
                let listener = UnixListener::bind(&path)?;
                assert!(exchange(&mut turn,"{}",&mut commands,stream.as_bytes(),listener).await.is_err());
                fs::remove_file(path)?;
                assert_eq!(commands.iter().filter(|&&b|b==b'\n').count(),1);
            }
            Ok(())
        }).await
    }
}
