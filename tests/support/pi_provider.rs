use laravel::{Result, testing::prelude::*};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

pub struct Provider(TcpListener);

impl Provider {
    pub async fn start() -> Result<Self> {
        Ok(Self(TcpListener::bind("127.0.0.1:0").await?))
    }

    pub async fn pending(&self) -> bool {
        tokio::time::timeout(std::time::Duration::from_millis(10), self.0.accept())
            .await
            .is_ok()
    }

    pub fn app(&self) -> Application {
        self.configure(crate::support::configured()).create()
    }

    pub fn configure(
        &self,
        builder: laravel::foundation::ApplicationBuilder,
    ) -> laravel::foundation::ApplicationBuilder {
        builder
            .with_env(
                "HUISIE_TEST_TELEGRAM_PORT",
                self.0.local_addr().unwrap().port().to_string(),
            )
            .with_env("PI_PROVIDER", "fixture")
            .with_env("PI_MODEL", "probe")
            .with_env("GOOGLE_CALENDAR_ID", "family")
    }

    // Each step is either a {name,params} tool call or the final structured answer.
    pub async fn serve(&self, script: &[Value]) -> Result<Vec<Value>> {
        self.serve_from(script, 0).await
    }

    pub async fn serve_from(&self, script: &[Value], offset: usize) -> Result<Vec<Value>> {
        let mut requests = Vec::new();
        for (index, step) in script.iter().enumerate() {
            let index = index + offset;
            let (mut client, _) = tokio::time::timeout(std::time::Duration::from_secs(10), self.0.accept()).await??;
            let mut reader = BufReader::new(&mut client);
            let mut line = String::new();
            reader.read_line(&mut line).await?;
            assert_eq!(line.trim(), "POST /v1/chat/completions HTTP/1.1");
            let mut length = 0;
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).await? > 0);
                if line == "\r\n" {
                    break;
                }
                if let Some(size) = line.to_lowercase().strip_prefix("content-length:") {
                    length = size.trim().parse::<usize>()?;
                }
            }
            assert!((1..=1_048_576).contains(&length));
            let mut body = vec![0; length];
            reader.read_exact(&mut body).await?;
            let request: Value = serde_json::from_slice(&body)?;
            assert_eq!(request["model"], "probe");
            assert_eq!(request["stream"], true);
            requests.push(request);

            if step.is_null() {
                tokio::time::pause();
                tokio::time::advance(std::time::Duration::from_secs(31)).await;
                tokio::time::resume();
                assert_eq!(reader.read(&mut [0]).await?, 0);
                continue;
            }

            let events = events(step, index);
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                events.len()
            );
            client.write_all(headers.as_bytes()).await?;
            client.write_all(events.as_bytes()).await?;
        }
        Ok(requests)
    }
}

pub fn result(request: &Value) -> Value {
    let last = request["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(last["role"], "tool");
    serde_json::from_str(last["content"].as_str().unwrap()).unwrap()
}

pub fn events(step: &Value, index: usize) -> String {
    let (delta, reason) = if let Some(name) = step.get("name") {
        (
            json!({"role":"assistant","tool_calls":[{
                "index":0,"id":format!("call_{index}"),"type":"function",
                "function":{"name":name,"arguments":step["params"].to_string()}
            }]}),
            "tool_calls",
        )
    } else {
        (json!({"role":"assistant","content":step.to_string()}), "stop")
    };
    let mut events = String::new();
    for (fields, finish) in [(delta, None), (json!({}), Some(reason))] {
        let chunk = json!({"id":"chatcmpl-fixture","object":"chat.completion.chunk","created":1,
            "model":"probe","choices":[{"index":0,"delta":fields,"finish_reason":finish}]});
        events.push_str(&format!("data: {chunk}\n\n"));
    }
    events.push_str("data: [DONE]\n\n");
    events
}

pub fn trip_script(months: u8, meeting: bool, offline: bool) -> Vec<Value> {
    let mut script = vec![
        json!({"name":"read_goals","params":{"period":"2027-01"}}),
        json!({"name":"simulate","params":{"base":"g1","kind":"trip","cents":45000,"months":months}}),
        json!({"name":"simulate","params":{"base":"g1","kind":"trip","cents":45000,"months":months+1}}),
    ];
    let mut answer = json!({"evidence":["g1","s1","s2"],"proposals":[],"missing":[]});
    if meeting {
        script.push(json!({"name":"find_slots","params":{"day":"2027-01-03","minutes":20}}));
        answer["evidence"] = json!(["g1", "s1", "s2", "t1"]);
        if offline {
            answer["missing"] = json!(["calendar"]);
        }
    }
    script.push(answer);
    script
}
