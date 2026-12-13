use crate::{Settings, model::RagMode};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    time::Duration,
};
use ureq::{Agent, Body, http::Response};

const API_LIMIT: u64 = 256 * 1024;
const RAG_KEY: &str = "SMOKE_TODO_RAG_API_KEY";
const MCP_PROTOCOL: &str = "2025-11-25";

fn agent() -> Agent {
    Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(25)))
        .max_redirects(0)
        .build()
        .into()
}

pub(crate) fn post(url: &str, token_env: &str, body: &Value) -> Result<Value> {
    let agent = agent();
    let mut request = agent.post(url);
    if let Ok(token) = std::env::var(token_env)
        && !token.is_empty()
    {
        request = request.header("Authorization", &format!("Bearer {token}"));
    }
    let mut response = request
        .send_json(body)
        .context("External API request failed")?;
    json_body(&mut response)
}

fn json_body(response: &mut Response<Body>) -> Result<Value> {
    let bytes = response
        .body_mut()
        .with_config()
        .limit(API_LIMIT)
        .read_to_vec()?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub(crate) fn search_rag(settings: &Settings, q: &str) -> Result<Value> {
    ensure!(!settings.rag_url.is_empty(), "RAG 주소를 설정하세요");
    let mail = matches!(settings.rag_mode, RagMode::MailMcp);
    let limit = if mail { 400 } else { 4096 };
    ensure!(
        !q.trim().is_empty() && q.chars().take(limit + 1).count() <= limit,
        "검색어를 확인하세요"
    );
    let params = json!({ "query": q, "limit": 20 });
    let response = if mail {
        Mcp::new(&settings.rag_url).call("search_mail", params)?
    } else {
        post(&settings.rag_url, RAG_KEY, &params)?
    };
    let rows = response["results"]
        .as_array()
        .context("RAG API must return a results array")?;
    Ok(json!(rows.iter().take(20).filter_map(|item| {
        let id = item["id"].as_str()?;
        let title = item[if mail { "subject" } else { "title" }].as_str()?;
        if id.len() > 4096 || id.is_empty() { return None; }
        let snippet = item[if mail { "excerpt" } else { "snippet" }].as_str().unwrap_or("");
        let description = if mail {
            format!("{snippet}\n{}\n{}", item["source"]["archive"].as_str().unwrap_or(""), item["source"]["member"].as_str().unwrap_or(""))
        } else {
            snippet.to_owned()
        };
        Some(json!({
            "source": "RAG", "id": id,
            "title": if title.trim().is_empty() { "(제목 없음)".into() } else { title.chars().take(120).collect::<String>() },
            "description": description.chars().take(2000).collect::<String>(),
        }))
    }).collect::<Vec<_>>()))
}

pub(crate) fn read_mail(settings: &Settings, id: &str) -> Result<Value> {
    ensure!(
        matches!(settings.rag_mode, RagMode::MailMcp) && !settings.rag_url.is_empty(),
        "메일 MCP 주소를 설정하세요"
    );
    ensure!(
        id.len() == 32
            && id
                .bytes()
                .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase()),
        "Invalid mail result ID"
    );
    let result =
        Mcp::new(&settings.rag_url).call("get_mail", json!({"mail_id":id,"limit":2000}))?;
    ensure!(result["status"] == "ok", "보관된 메일을 찾을 수 없습니다");
    Ok(json!({
        "text":result["body_excerpt"],
        "archive":result["source"]["archive"],
        "member":result["source"]["member"],
    }))
}

pub(crate) struct Mcp<'a> {
    agent: Agent,
    url: &'a str,
    protocol: String,
    session: Option<String>,
    token: Option<String>,
}

impl<'a> Mcp<'a> {
    pub(crate) fn new(url: &'a str) -> Self {
        Self {
            agent: agent(),
            url,
            protocol: MCP_PROTOCOL.into(),
            session: None,
            token: std::env::var(RAG_KEY)
                .ok()
                .filter(|value| !value.is_empty()),
        }
    }

    pub(crate) fn call(self, tool: &str, arguments: Value) -> Result<Value> {
        let result = self.request("tools/call", json!({"name":tool,"arguments":arguments}))?;
        ensure!(result["isError"] != true, "MCP tool returned an error");
        if let Some(embedded) = result.get("structuredContent") {
            return Ok(embedded.clone());
        }
        let text = result["content"]
            .as_array()
            .and_then(|entries| entries.iter().find_map(|entry| entry["text"].as_str()))
            .context("MCP tool returned no JSON content")?;
        Ok(serde_json::from_str(text)?)
    }

    fn request(mut self, method: &str, params: Value) -> Result<Value> {
        let mut init = self.send(&json!({
            "jsonrpc":"2.0","id":1,"method":"initialize",
            "params":{"protocolVersion":MCP_PROTOCOL,"capabilities":{},
                "clientInfo":{"name":"smoke-todo","version":env!("CARGO_PKG_VERSION")}},
        }))?;
        self.session = init
            .headers()
            .get("mcp-session-id")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let hello = rpc_result(&mut init, 1)?;
        self.protocol = hello["protocolVersion"]
            .as_str()
            .context("Missing MCP protocol version")?
            .to_owned();
        ensure!(
            matches!(
                self.protocol.as_str(),
                "2025-11-25" | "2025-06-18" | "2025-03-26"
            ),
            "Unsupported MCP protocol version"
        );
        self.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        let mut response = self.send(&json!({
            "jsonrpc":"2.0","id":2,"method":method,"params":params,
        }))?;
        rpc_result(&mut response, 2)
    }

    fn send(&self, body: &Value) -> Result<Response<Body>> {
        let mut request = self
            .agent
            .post(self.url)
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", self.protocol.as_str());
        if let Some(session) = &self.session {
            request = request.header("Mcp-Session-Id", session.as_str());
        }
        if let Some(token) = &self.token {
            request = request.header("Authorization", &format!("Bearer {token}"));
        }
        request.send_json(body).context("MCP 요청에 실패했습니다")
    }
}

impl Drop for Mcp<'_> {
    fn drop(&mut self) {
        if let Some(session) = &self.session {
            let mut request = self
                .agent
                .delete(self.url)
                .config()
                .timeout_global(Some(Duration::from_secs(2)))
                .build()
                .header("MCP-Protocol-Version", self.protocol.as_str())
                .header("Mcp-Session-Id", session.as_str());
            if let Some(token) = &self.token {
                request = request.header("Authorization", &format!("Bearer {token}"));
            }
            let _ = request.call();
        }
    }
}

fn rpc_result(response: &mut Response<Body>, id: i64) -> Result<Value> {
    let sse = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/event-stream"));
    let mut message = if sse {
        let reader = response.body_mut().with_config().limit(API_LIMIT).reader();
        let mut event = String::new();
        let mut result = None;
        for line in BufReader::new(reader).lines() {
            let line = line?;
            if let Some(data) = line.strip_prefix("data:") {
                if !event.is_empty() {
                    event.push('\n');
                }
                event.push_str(data.strip_prefix(' ').unwrap_or(data));
            } else if line.is_empty() && !event.is_empty() {
                let value: Value = serde_json::from_str(&event)?;
                if value["id"] == id {
                    result = Some(value);
                    break;
                }
                event.clear();
            }
        }
        result.context("MCP stream did not return the requested response")?
    } else {
        json_body(response)?
    };
    ensure!(message["id"] == id, "Unexpected MCP response ID");
    if let Some(code) = message["error"]["code"].as_i64() {
        bail!("MCP error {code}");
    }
    let result = message["result"].take();
    ensure!(!result.is_null(), "Empty MCP response");
    Ok(result)
}
