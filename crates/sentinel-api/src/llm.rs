//! Ollama client.
//!
//! Streams `/api/chat` with tools declared. Two things here are not obvious and
//! both cost an evening if you get them wrong:
//!
//! - Ollama streams NDJSON, one JSON object per line, not SSE. A partial line
//!   at a chunk boundary is normal and must be buffered.
//! - A model without native tool support does not fail loudly. It returns
//!   prose describing the call it would like to make, which looks like a model
//!   that is merely being unhelpful. [`probe_tool_support`] checks up front so
//!   the failure names its cause.

use anyhow::{bail, Context, Result};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub struct Ollama {
    base: String,
    http: reqwest::Client,
    pub model: String,
    /// Qwen3 and friends reason before answering. The reasoning is genuinely
    /// useful, but on a 4B model on CPU it can run for minutes before the
    /// first visible token, and for tool *routing* — which is all the model
    /// does here, since chaining is deterministic in Rust — it buys little.
    /// Off by default; set SENTINEL_THINK=1 to watch it reason.
    pub think: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub function: FunctionCall,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionCall {
    pub name: String,
    pub arguments: Value,
}

/// One piece of a streamed turn.
#[derive(Debug, Clone)]
pub enum Chunk {
    Thinking(String),
    Token(String),
    ToolCalls(Vec<ToolCall>),
    Done,
}

impl Ollama {
    pub fn new(base: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            think: std::env::var("SENTINEL_THINK").is_ok_and(|v| v != "0"),
            base: base.into().trim_end_matches('/').to_string(),
            http: reqwest::Client::builder()
                // Generation on CPU is slow; a default 30s timeout would cut
                // off perfectly healthy turns.
                .timeout(std::time::Duration::from_secs(600))
                .build()
                .expect("client"),
            model: model.into(),
        }
    }

    pub async fn installed(&self) -> Result<Vec<String>> {
        let v: Value = self
            .http
            .get(format!("{}/api/tags", self.base))
            .send()
            .await
            .context("Ollama is not reachable. Is `ollama serve` running?")?
            .json()
            .await?;
        Ok(v["models"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|m| m["name"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Fails fast when the selected model cannot call tools, with the fix in
    /// the message rather than in a log somewhere.
    pub async fn probe_tool_support(&self) -> Result<()> {
        let body = json!({
            "model": self.model,
            "messages": [{"role": "user", "content": "ping"}],
            "stream": false,
            "tools": [{
                "type": "function",
                "function": {
                    "name": "noop",
                    "description": "does nothing",
                    "parameters": {"type": "object", "properties": {}}
                }
            }]
        });
        let res = self
            .http
            .post(format!("{}/api/chat", self.base))
            .json(&body)
            .send()
            .await
            .context("Ollama is not reachable. Is `ollama serve` running?")?;

        if !res.status().is_success() {
            let text = res.text().await.unwrap_or_default();
            if text.contains("does not support tools") {
                bail!(
                    "{} cannot call tools, so it cannot drive this application. \
                     Try `ollama pull qwen3:4b` and select it instead.",
                    self.model
                );
            }
            bail!("Ollama returned an error for {}: {text}", self.model);
        }
        Ok(())
    }

    /// One non-streaming call with a forced JSON shape.
    ///
    /// Ollama's `format` parameter constrains decoding to a schema, so the
    /// model cannot ramble — it has to emit matching JSON. For a 4B model this
    /// is dramatically more reliable than tool calling, which is free-form
    /// generation that merely happens to be *expected* to produce a call.
    pub async fn structured(&self, messages: &[Message], schema: Value) -> Result<Value> {
        let body = json!({
            "model": self.model,
            "messages": messages,
            "stream": false,
            "format": schema,
            "keep_alive": "30m",
            // Reasoning is explicitly off here whatever the global setting:
            // this call has one job and thinking about it is pure latency.
            "think": false,
            "options": { "temperature": 0.1, "repeat_penalty": 1.15, "num_predict": 256 }
        });
        let res = self
            .http
            .post(format!("{}/api/chat", self.base))
            .json(&body)
            .send()
            .await?;
        if !res.status().is_success() {
            bail!("Ollama: {}", res.text().await.unwrap_or_default());
        }
        let v: Value = res.json().await?;
        let content = v["message"]["content"].as_str().unwrap_or("{}");
        serde_json::from_str(content)
            .with_context(|| format!("model did not return valid JSON: {content}"))
    }

    /// Plain streamed generation, no tools and no schema.
    pub async fn narrate(
        &self,
        messages: &[Message],
        mut on: impl FnMut(&str),
    ) -> Result<String> {
        let body = json!({
            "model": self.model,
            "messages": messages,
            "stream": true,
            "keep_alive": "30m",
            "think": false,
            "options": { "temperature": 0.3, "num_predict": 300 }
        });
        let res = self
            .http
            .post(format!("{}/api/chat", self.base))
            .json(&body)
            .send()
            .await?;
        if !res.status().is_success() {
            bail!("Ollama: {}", res.text().await.unwrap_or_default());
        }
        let mut stream = res.bytes_stream();
        let mut buf = String::new();
        let mut out = String::new();
        let mut in_think = false;
        while let Some(chunk) = stream.next().await {
            buf.push_str(&String::from_utf8_lossy(&chunk?));
            while let Some(nl) = buf.find('\n') {
                let line = buf[..nl].trim().to_string();
                buf.drain(..=nl);
                if line.is_empty() {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                if let Some(c) = v["message"]["content"].as_str() {
                    // Some builds emit reasoning inline as <think>…</think>
                    // rather than in the `thinking` field, and `think: false`
                    // does not always suppress it. Strip it rather than
                    // presenting a model's scratchpad as the answer.
                    for piece in split_think(c, &mut in_think) {
                        out.push_str(&piece);
                        on(&piece);
                    }
                }
                if v["done"].as_bool() == Some(true) {
                    return Ok(out);
                }
            }
        }
        Ok(out)
    }

    /// Streams one assistant turn.
    pub async fn chat(
        &self,
        messages: &[Message],
        tools: &[Value],
        mut on: impl FnMut(Chunk),
    ) -> Result<Message> {
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "tools": tools,
            "stream": true,
            "options": {
                "temperature": 0.2,
                // Enough for the tool-call JSON and a short answer. Unbounded
                // generation on CPU is how a turn appears to hang.
                "num_predict": 1024
            }
        });
        if !self.think {
            // Ignored by models without a thinking mode.
            body["think"] = json!(false);
        }

        let res = self
            .http
            .post(format!("{}/api/chat", self.base))
            .json(&body)
            .send()
            .await?;
        if !res.status().is_success() {
            bail!("Ollama: {}", res.text().await.unwrap_or_default());
        }

        let mut stream = res.bytes_stream();
        let mut buf = String::new();
        let mut final_msg = Message {
            role: "assistant".into(),
            content: String::new(),
            thinking: None,
            tool_calls: None,
            tool_name: None,
        };

        while let Some(chunk) = stream.next().await {
            buf.push_str(&String::from_utf8_lossy(&chunk?));
            // NDJSON: a chunk can split a line, so only complete lines are parsed
            // and the remainder stays buffered.
            while let Some(nl) = buf.find('\n') {
                let line = buf[..nl].trim().to_string();
                buf.drain(..=nl);
                if line.is_empty() {
                    continue;
                }
                let v: Value = match serde_json::from_str(&line) {
                    Ok(v) => v,
                    Err(_) => continue,
                };

                if let Some(t) = v["message"]["thinking"].as_str() {
                    if !t.is_empty() {
                        final_msg.thinking.get_or_insert_with(String::new).push_str(t);
                        on(Chunk::Thinking(t.to_string()));
                    }
                }
                if let Some(c) = v["message"]["content"].as_str() {
                    if !c.is_empty() {
                        final_msg.content.push_str(c);
                        on(Chunk::Token(c.to_string()));
                    }
                }
                if let Some(tc) = v["message"]["tool_calls"].as_array() {
                    let calls: Vec<ToolCall> = tc
                        .iter()
                        .filter_map(|c| serde_json::from_value(c.clone()).ok())
                        .collect();
                    if !calls.is_empty() {
                        on(Chunk::ToolCalls(calls.clone()));
                        final_msg.tool_calls = Some(calls);
                    }
                }
                if v["done"].as_bool() == Some(true) {
                    on(Chunk::Done);
                    return Ok(final_msg);
                }
            }
        }
        Ok(final_msg)
    }
}


/// Unified client for local Ollama or hosted Gemini API.
pub enum LlmClient {
    Ollama(Ollama),
    Gemini(Gemini),
}

impl LlmClient {
    pub async fn structured(&self, messages: &[Message], schema: Value) -> Result<Value> {
        match self {
            Self::Ollama(o) => o.structured(messages, schema).await,
            Self::Gemini(g) => g.structured(messages, schema).await,
        }
    }

    pub async fn narrate(&self, messages: &[Message], on: impl FnMut(&str)) -> Result<String> {
        match self {
            Self::Ollama(o) => o.narrate(messages, on).await,
            Self::Gemini(g) => g.narrate(messages, on).await,
        }
    }
}

pub struct Gemini {
    api_key: String,
    model: String,
    http: reqwest::Client,
}

impl Gemini {
    pub fn new(api_key: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            model: model.into(),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(60))
                .build()
                .expect("client"),
        }
    }

    fn build_request(&self, messages: &[Message], gen_cfg: Value) -> Value {
        let mut system_parts = Vec::new();
        let mut contents = Vec::new();
        for m in messages {
            if m.role == "system" {
                system_parts.push(json!({ "text": m.content }));
            } else {
                let role = if m.role == "assistant" { "model" } else { "user" };
                contents.push(json!({ "role": role, "parts": [{ "text": m.content }] }));
            }
        }
        let mut body = json!({
            "contents": contents,
            "generationConfig": gen_cfg,
        });
        if !system_parts.is_empty() {
            body["systemInstruction"] = json!({ "parts": system_parts });
        }
        body
    }

    async fn post_with_retry(&self, body: &Value) -> Result<Value> {
        // Retry transient network/429/503 errors, and fall back to
        // gemini-3.1-flash-lite if the primary model is overloaded.
        // Always pass the API key via `x-goog-api-key` header (never in the URL)
        // so reqwest error messages can never leak the key into logs or the UI.
        let models = [self.model.as_str(), "gemini-3.1-flash-lite"];
        let mut last_err = String::new();
        for (mi, model) in models.iter().enumerate() {
            if mi > 0 && *model == self.model {
                continue;
            }
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
            );
            for attempt in 1..=3u64 {
                let res = match self
                    .http
                    .post(&url)
                    .header("x-goog-api-key", &self.api_key)
                    .json(body)
                    .send()
                    .await
                {
                    Ok(r) => r,
                    Err(e) => {
                        last_err = format!("Gemini request failed for {model}: {e}");
                        if attempt < 3 {
                            tokio::time::sleep(std::time::Duration::from_millis(800 * attempt)).await;
                            continue;
                        }
                        break;
                    }
                };
                let status = res.status();
                if status.is_success() {
                    return Ok(res.json().await?);
                }
                let text = res.text().await.unwrap_or_default();
                last_err = format!("Gemini API error ({status}): {text}");
                if (status.as_u16() == 503 || status.as_u16() == 429) && attempt < 3 {
                    tokio::time::sleep(std::time::Duration::from_millis(800 * attempt)).await;
                    continue;
                }
                break;
            }
        }
        bail!("{last_err}")
    }

    pub async fn structured(&self, messages: &[Message], schema: Value) -> Result<Value> {
        let gen_cfg = json!({
            "temperature": 0.1,
            "maxOutputTokens": 512,
            "thinkingConfig": { "thinkingBudget": 0 },
            "responseMimeType": "application/json",
            "responseSchema": to_gemini_schema(&schema),
        });
        let v = self.post_with_retry(&self.build_request(messages, gen_cfg)).await?;
        let text = v["candidates"][0]["content"]["parts"]
            .as_array()
            .and_then(|parts| {
                parts.iter().rev().find_map(|p| {
                    if p.get("thought").and_then(|t| t.as_bool()) == Some(true) {
                        return None;
                    }
                    p.get("text").and_then(|t| t.as_str())
                })
            })
            .unwrap_or("{}");
        tracing::info!(model = %self.model, raw = %text, "gemini structured response");
        // Extract the JSON object even if wrapped in prose or ```json fences.
        let slice = match (text.find('{'), text.rfind('}')) {
            (Some(start), Some(end)) if start <= end => &text[start..=end],
            _ => text,
        };
        serde_json::from_str(slice)
            .with_context(|| format!("Gemini did not return valid JSON: {text}"))
    }

    pub async fn narrate(
        &self,
        messages: &[Message],
        mut on: impl FnMut(&str),
    ) -> Result<String> {
        let gen_cfg = json!({
            "temperature": 0.3,
            "maxOutputTokens": 512,
            "thinkingConfig": { "thinkingBudget": 0 },
        });
        let v = self.post_with_retry(&self.build_request(messages, gen_cfg)).await?;
        let text = v["candidates"][0]["content"]["parts"]
            .as_array()
            .and_then(|parts| {
                parts.iter().rev().find_map(|p| {
                    if p.get("thought").and_then(|t| t.as_bool()) == Some(true) {
                        return None;
                    }
                    p.get("text").and_then(|t| t.as_str())
                })
            })
            .unwrap_or("")
            .to_string();
        tracing::info!(model = %self.model, chars = text.len(), "gemini narrate response");
        if !text.is_empty() {
            on(&text);
        }
        Ok(text)
    }
}

/// Converts JSON Schema Draft 7 nullable unions (`"type": ["string", "null"]`)
/// into Gemini's OpenAPI 3.0 subset (`"type": "string", "nullable": true`).
fn to_gemini_schema(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, val) in map {
                if k == "type" {
                    if let Value::Array(arr) = val {
                        let nullable = arr.iter().any(|x| x.as_str() == Some("null"));
                        if let Some(primary) = arr.iter().find(|x| x.as_str() != Some("null")) {
                            out.insert("type".into(), primary.clone());
                        }
                        if nullable {
                            out.insert("nullable".into(), json!(true));
                        }
                        continue;
                    }
                }
                if k == "enum" {
                    if let Value::Array(arr) = val {
                        let cleaned: Vec<Value> = arr.iter().filter(|x| !x.is_null()).cloned().collect();
                        out.insert("enum".into(), Value::Array(cleaned));
                        continue;
                    }
                }
                out.insert(k.clone(), to_gemini_schema(val));
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(to_gemini_schema).collect()),
        other => other.clone(),
    }
}

/// Removes `<think>…</think>` spans from a streamed token sequence, carrying
/// the open/closed state across chunk boundaries.
fn split_think(chunk: &str, in_think: &mut bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = chunk;
    loop {
        if *in_think {
            match rest.find("</think>") {
                Some(i) => {
                    rest = &rest[i + 8..];
                    *in_think = false;
                }
                None => return out,
            }
        } else {
            match rest.find("<think>") {
                Some(i) => {
                    if i > 0 {
                        out.push(rest[..i].to_string());
                    }
                    rest = &rest[i + 7..];
                    *in_think = true;
                }
                None => {
                    if !rest.is_empty() {
                        out.push(rest.to_string());
                    }
                    return out;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasoning_spans_are_stripped_from_the_answer() {
        let mut st = false;
        let got: Vec<String> = ["Hello <think>I should", " consider</think> world"]
            .iter()
            .flat_map(|c| split_think(c, &mut st))
            .collect();
        assert_eq!(got.concat(), "Hello  world");
    }

    #[test]
    fn an_unterminated_reasoning_span_suppresses_the_rest() {
        let mut st = false;
        let got: Vec<String> = ["ok <think>still going", " and going"]
            .iter()
            .flat_map(|c| split_think(c, &mut st))
            .collect();
        assert_eq!(got.concat(), "ok ");
        assert!(st);
    }

    #[test]
    fn plain_text_passes_through() {
        let mut st = false;
        assert_eq!(split_think("just an answer", &mut st), vec!["just an answer"]);
    }

    #[test]
    fn gemini_schema_converts_nullable_types_and_enums() {
        let s = json!({
            "type": "object",
            "properties": {
                "pathogen": { "type": ["string", "null"], "enum": ["prrsv-2", null] }
            }
        });
        let g = to_gemini_schema(&s);
        assert_eq!(g["properties"]["pathogen"]["type"], "string");
        assert_eq!(g["properties"]["pathogen"]["nullable"], true);
        assert_eq!(g["properties"]["pathogen"]["enum"], json!(["prrsv-2"]));
    }
}
