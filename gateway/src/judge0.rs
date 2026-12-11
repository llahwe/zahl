use anyhow::{anyhow, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use zahl_proto::v1::Judge0ExecutionResult;

/// Client for self-hosted Judge0 CE sandbox (`http://127.0.0.1:2358` on internal network).
#[derive(Clone)]
pub struct Judge0Client {
    base_url: String,
    http: reqwest::Client,
}

#[derive(Debug, Serialize)]
struct SubmissionPayload {
    language_id: i32,
    source_code: String,
    expected_output: Option<String>,
    cpu_time_limit: f32,
    memory_limit: i32,
    enable_network: bool,
}

#[derive(Debug, Deserialize)]
struct SubmissionResponse {
    status: Judge0Status,
    stdout: Option<String>,
    stderr: Option<String>,
    compile_output: Option<String>,
    time: Option<String>,
    memory: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct Judge0Status {
    id: i32,
    description: String,
}

impl Judge0Client {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            http: reqwest::Client::new(),
        }
    }

    pub async fn execute(
        &self,
        language_id: i32,
        source_code: &str,
        expected_stdout: Option<&str>,
        cpu_time_limit_ms: i32,
        memory_limit_kb: i32,
    ) -> Result<Judge0ExecutionResult> {
        let payload = SubmissionPayload {
            language_id,
            source_code: STANDARD.encode(source_code.as_bytes()),
            expected_output: expected_stdout
                .filter(|s| !s.is_empty())
                .map(|s| STANDARD.encode(s.as_bytes())),
            cpu_time_limit: (cpu_time_limit_ms.max(500) as f32) / 1000.0,
            memory_limit: memory_limit_kb.max(32_000),
            enable_network: false,
        };

        let url = format!("{}/submissions?base64_encoded=true&wait=true", self.base_url);
        let resp = self.http.post(&url).json(&payload).send().await?;
        if !resp.status().is_success() {
            return Err(anyhow!("Judge0 returned HTTP {}", resp.status()));
        }
        let body: SubmissionResponse = resp.json().await?;
        let decode_opt = |opt: Option<String>| -> String {
            opt.and_then(|s| STANDARD.decode(s.trim()).ok())
                .map(|b| String::from_utf8_lossy(&b).to_string())
                .unwrap_or_default()
        };
        let time_ms = body
            .time
            .as_deref()
            .and_then(|t| t.parse::<f32>().ok())
            .map(|s| (s * 1000.0) as i32)
            .unwrap_or(0);
        // Judge0 status id 3 == Accepted
        let passed = body.status.id == 3;
        Ok(Judge0ExecutionResult {
            status_id: body.status.id,
            status_description: body.status.description,
            stdout: decode_opt(body.stdout),
            stderr: decode_opt(body.stderr),
            compile_output: decode_opt(body.compile_output),
            time_ms,
            memory_kb: body.memory.unwrap_or(0),
            passed,
        })
    }
}
