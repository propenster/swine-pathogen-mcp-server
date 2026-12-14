//! The application API: what the browser talks to.
//!
//! This process is the MCP *host*. It owns the conversation, decides which
//! tools exist, calls the model, dispatches tool calls, and streams the whole
//! thing to the browser as SSE. The browser never sees MCP.
//!
//! Tools are dispatched in-process against the same `SentinelServer` that
//! `sentinel-mcp` exposes over stdio, so there is one implementation and two
//! front doors: this one for the web app, and the stdio binary for Claude
//! Desktop.

mod llm;
mod plan;

use axum::{
    extract::State,
    response::{sse::Event, IntoResponse, Sse},
    routing::{get, post},
    Json, Router,
};
use futures::stream::Stream;
use llm::{Chunk, Message, Ollama};
use rmcp::model::CallToolRequestParams;
use rmcp::service::{RoleClient, RunningService};
use rmcp::transport::TokioChildProcess;
use rmcp::ServiceExt;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::mpsc;

#[derive(Clone)]
struct App {
    /// A real MCP client over stdio to a `sentinel-mcp` child process.
    ///
    /// Dispatching in-process would be marginally faster and would skip a
    /// serialisation hop, but it would also mean the web path and the Claude
    /// Desktop path exercise different code. Speaking the protocol here means
    /// a bug in the tool surface shows up in development rather than only in
    /// someone else's MCP client.
    mcp: Arc<RunningService<RoleClient, ()>>,
    tools: Arc<Vec<Value>>,
    instructions: Arc<str>,
    ollama_base: String,
    default_model: String,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "sentinel=info,tower_http=warn".into()),
        )
        .init();

    if std::env::args().any(|a| a == "--health") {
        println!("ok");
        return Ok(());
    }

    let ollama_base =
        std::env::var("SENTINEL_LLM_BASE").unwrap_or_else(|_| "http://127.0.0.1:11434".into());
    let default_model =
        std::env::var("SENTINEL_MODEL").unwrap_or_else(|_| "qwen3:4b".into());

    // Spawn the MCP server and complete the handshake before serving traffic,
    // so a broken tool surface fails at boot rather than on a user's question.
    let mcp_bin = std::env::var("SENTINEL_MCP_BIN").unwrap_or_else(|_| {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("sentinel-mcp")))
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "sentinel-mcp".into())
    });
    let mut cmd = tokio::process::Command::new(&mcp_bin);
    cmd.arg("stdio");
    for key in ["SENTINEL_CORPUS_VERSION", "SENTINEL_DB", "SENTINEL_MAX_HEAVY_JOBS",
                "SENTINEL_PYTHON_SANDBOX", "NCBI_API_KEY"] {
        if let Ok(v) = std::env::var(key) {
            cmd.env(key, v);
        }
    }
    let mcp = ()
        .serve(TokioChildProcess::new(cmd)?)
        .await
        .map_err(|e| anyhow::anyhow!("could not start {mcp_bin}: {e}. Build it with `cargo build --release`."))?;

    let listed = mcp.list_all_tools().await?;
    tracing::info!(tools = listed.len(), "mcp server ready");
    let tools: Vec<Value> = listed
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": flatten_schema(&json!(t.input_schema)),
                }
            })
        })
        .collect();
    let schema_bytes: usize = tools.iter().map(|t| t.to_string().len()).sum();
    tracing::info!(bytes = schema_bytes, "tool schemas (~{} tokens/turn)", schema_bytes / 4);
    let instructions: Arc<str> = mcp
        .peer_info()
        .and_then(|i| i.instructions.clone())
        .unwrap_or_else(|| "You are a swine pathogen surveillance assistant.".into())
        .into();

    let app = App {
        mcp: Arc::new(mcp),
        tools: Arc::new(tools),
        instructions,
        ollama_base: ollama_base.clone(),
        default_model: default_model.clone(),
    };

    // Reported at boot rather than discovered on the first question: a model
    // that cannot call tools fails in a way that looks like a bad answer.
    match Ollama::new(&ollama_base, &default_model).installed().await {
        Ok(tags) => {
            tracing::info!(count = tags.len(), "ollama reachable");
            if !tags.iter().any(|t| t.starts_with(default_model.split(':').next().unwrap())) {
                tracing::warn!("{default_model} is not pulled. Run: ollama pull {default_model}");
            }
        }
        Err(e) => tracing::warn!("ollama not reachable at {ollama_base}: {e}"),
    }

    // Lets you see exactly what the model is handed. If a model will not call
    // a tool, this is the first thing to look at.
    if std::env::args().any(|a| a == "--dump-tools") {
        println!("{}", serde_json::to_string_pretty(&app.tools)?);
        return Ok(());
    }

    let addr = std::env::var("SENTINEL_API_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let router = Router::new()
        .route("/v1/health", get(health))
        .route("/v1/coverage", get(coverage))
        .route("/v1/models", get(models))
        .route("/v1/ask", post(ask))
        .layer(tower_http::trace::TraceLayer::new_for_http())
        .with_state(app);

    tracing::info!(%addr, model = %default_model, "sentinel-api listening");
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    axum::serve(listener, router).await?;
    Ok(())
}


async fn health(State(app): State<App>) -> impl IntoResponse {
    let ollama = Ollama::new(&app.ollama_base, &app.default_model);
    let (reachable, installed) = match ollama.installed().await {
        Ok(v) => (true, v),
        Err(_) => (false, vec![]),
    };
    Json(json!({
        "ok": true,
        "ollama": { "reachable": reachable, "base": app.ollama_base, "installed": installed },
        "tools": app.tools.len(),
    }))
}

async fn models(State(app): State<App>) -> impl IntoResponse {
    let installed = Ollama::new(&app.ollama_base, &app.default_model)
        .installed()
        .await
        .unwrap_or_default();
    Json(json!({ "installed": installed, "default": app.default_model }))
}

async fn coverage(State(app): State<App>) -> impl IntoResponse {
    // Routed through the MCP server rather than opening the corpus a second
    // time: DuckDB has one writer, and two independent handles to the same
    // file is the class of bug that only shows up under load.
    let res = app
        .mcp
        .call_tool(CallToolRequestParams::new("corpus_coverage"))
        .await;

    let Ok(r) = res else {
        return Json(json!({
            "version": "unknown", "degraded": true, "strata": [],
            "note": "The MCP server did not answer. Corpus state is unknown — \
                     do not treat an empty result as an absence of pathogen."
        }));
    };

    let body = r.structured_content.unwrap_or_else(|| json!({}));
    let strata = body.get("strata").cloned().unwrap_or_else(|| json!([]));
    let empty = strata.as_array().is_none_or(|a| a.is_empty());

    Json(json!({
        "version": body.get("corpus_version").and_then(|v| v.as_str()).unwrap_or("unversioned"),
        "last_ingest": body.get("last_ingest").cloned().unwrap_or(json!(null)),
        "earliest": strata.as_array().and_then(|a| a.iter()
            .filter_map(|s| s.get("earliest").and_then(|v| v.as_str())).min()),
        "latest": strata.as_array().and_then(|a| a.iter()
            .filter_map(|s| s.get("latest").and_then(|v| v.as_str())).max()),
        // `degraded` drives the red "corpus unreachable" label in the UI. An
        // empty corpus is a degraded corpus: the user has to see that before
        // reading any number on the page.
        "degraded": empty,
        "strata": strata.as_array().map(|a| a.iter().map(|s| json!({
            "pathogen": s.get("pathogen"),
            "gene": s.get("gene"),
            "records": s.get("records"),
        })).collect::<Vec<_>>()).unwrap_or_default(),
        "note": body.get("interpretation_note").cloned().unwrap_or(json!(null)),
    }))
}

#[derive(Deserialize)]
struct AskRequest {
    question: String,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    sequences: Vec<Attachment>,
}

#[derive(Deserialize)]
struct Attachment {
    name: String,
    #[serde(default)]
    fasta: String,
}

async fn ask(
    State(app): State<App>,
    Json(req): Json<AskRequest>,
) -> Sse<impl Stream<Item = Result<Event, std::convert::Infallible>>> {
    let (tx, rx) = mpsc::channel::<Value>(64);
    let model = req.model.unwrap_or_else(|| app.default_model.clone());

    tokio::spawn(async move {
        if let Err(e) = run_turn(app, req.question, req.sequences, model, &tx).await {
            let _ = tx.send(json!({"type": "error", "message": e.to_string()})).await;
        }
        let _ = tx.send(json!({"type": "done"})).await;
    });

    let stream = tokio_stream::wrappers::ReceiverStream::new(rx)
        .map(|v| Ok(Event::default().data(v.to_string())));
    use tokio_stream::StreamExt as _;
    Sse::new(stream).keep_alive(axum::response::sse::KeepAlive::default())
}

async fn run_turn(
    app: App,
    question: String,
    attachments: Vec<Attachment>,
    model: String,
    tx: &mpsc::Sender<Value>,
) -> anyhow::Result<()> {
    let ollama = Ollama::new(&app.ollama_base, &model);

    let mut note = String::new();
    for a in &attachments {
        if a.fasta.is_empty() {
            continue;
        }
        let n = a.fasta.lines().filter(|l| l.starts_with('>')).count();
        note.push_str(&format!("\n[attached: {} — {n} sequences]", a.name));
    }

    // ---- 1. Route. One constrained call; the schema makes prose impossible.
    let _ = tx.send(json!({"type": "tool_start", "tool": "route", "summary": "reading the question"})).await;
    let t0 = std::time::Instant::now();

    let summary = corpus_summary(&app).await;
    let messages = vec![
        llm::Message {
            role: "system".into(),
            content: plan::prompt(&summary),
            thinking: None, tool_calls: None, tool_name: None,
        },
        llm::Message {
            role: "user".into(),
            content: format!("{question}{note}"),
            thinking: None, tool_calls: None, tool_name: None,
        },
    ];

    let raw = ollama.structured(&messages, plan::schema()).await?;
    let plan: plan::Plan = serde_json::from_value(raw.clone())
        .map_err(|e| anyhow::anyhow!("could not read the routing result ({e}): {raw}"))?;

    let _ = tx.send(json!({
        "type": "tool_end", "tool": "route",
        "ms": t0.elapsed().as_millis() as u64, "ok": true
    })).await;

    // ---- 2. Execute deterministically.
    let Some((tool, args)) = plan.to_tool_call("ORF5") else {
        let msg = match plan.intent {
            plan::Intent::Advanced =>
                "That needs alignment, tree building or classification. Those tools exist \
                 but are not wired into this routing path yet — classification in particular \
                 is not implemented, so lineage questions cannot be answered.",
            _ => "That does not look like a question about this sequence corpus. \
                  Ask about record counts, geography, dates or specific accessions.",
        };
        for word in msg.split_inclusive(' ') {
            let _ = tx.send(json!({"type": "token", "text": word})).await;
        }
        return Ok(());
    };

    let t1 = std::time::Instant::now();
    let _ = tx.send(json!({
        "type": "tool_start", "tool": tool, "summary": summarise(&args)
    })).await;

    let result = app
        .mcp
        .call_tool({
            let p = CallToolRequestParams::new(tool.clone());
            match args.as_object().cloned() {
                Some(a) => p.with_arguments(a),
                None => p,
            }
        })
        .await;

    let (ok, payload) = match result {
        Ok(r) => (
            !r.is_error.unwrap_or(false),
            r.structured_content.clone().unwrap_or_else(|| json!({})),
        ),
        Err(e) => (false, json!({ "error": e.to_string() })),
    };

    let _ = tx.send(json!({
        "type": "tool_end", "tool": tool,
        "ms": t1.elapsed().as_millis() as u64, "ok": ok
    })).await;

    if ok {
        if let Some(kind) = result_kind(&tool) {
            let _ = tx.send(json!({"type": "result", "kind": kind, "payload": payload})).await;
        }
    }

    // ---- 3. Narrate. No tools, no schema, nothing to plan.
    let narrate = vec![
        llm::Message {
            role: "system".into(),
            content:
                "Answer the question from the data below in two or three sentences. \
                 Use the exact numbers given. If n is zero say the corpus holds no matching \
                 records — never that the pathogen is absent. If a caveat is present, \
                 mention it. Do not mention tools or JSON."
                    .into(),
            thinking: None, tool_calls: None, tool_name: None,
        },
        llm::Message {
            role: "user".into(),
            content: format!(
                "Question: {question}\n\nData:\n{}",
                serde_json::to_string_pretty(&payload).unwrap_or_default()
            ),
            thinking: None, tool_calls: None, tool_name: None,
        },
    ];

    let tx2 = tx.clone();
    let text = ollama
        .narrate(&narrate, move |t| {
            let _ = tx2.try_send(json!({"type": "token", "text": t}));
        })
        .await?;

    // A silent model is worse than a blunt fallback: the data is already on
    // screen, so say what it shows rather than leaving the turn empty.
    if text.trim().is_empty() {
        let fallback = describe(&payload);
        for word in fallback.split_inclusive(' ') {
            let _ = tx.send(json!({"type": "token", "text": word})).await;
        }
    }
    Ok(())
}

/// A one-line description of the corpus, so the router knows what exists
/// before it decides what to ask for.
async fn corpus_summary(app: &App) -> String {
    let Ok(r) = app.mcp.call_tool(CallToolRequestParams::new("corpus_coverage")).await else {
        return "unknown".into();
    };
    let body = r.structured_content.unwrap_or_else(|| json!({}));
    let strata = body["strata"].as_array().cloned().unwrap_or_default();
    if strata.is_empty() {
        return "nothing yet — the corpus is empty".into();
    }
    strata
        .iter()
        .map(|s| {
            format!(
                "- {} {}: {} records, {} to {}",
                s["pathogen"].as_str().unwrap_or("?"),
                s["gene"].as_str().unwrap_or("?"),
                s["records"].as_u64().unwrap_or(0),
                s["earliest"].as_str().unwrap_or("?"),
                s["latest"].as_str().unwrap_or("?")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Deterministic prose for the case where the model produces nothing.
fn describe(payload: &Value) -> String {
    if let Some(strata) = payload["strata"].as_array() {
        if strata.is_empty() {
            return "The corpus holds no records yet.".into();
        }
        return strata
            .iter()
            .map(|s| {
                format!(
                    "{} {}: {} records ({} analysis-grade), {} to {}.",
                    s["pathogen"].as_str().unwrap_or("?"),
                    s["gene"].as_str().unwrap_or("?"),
                    s["records"].as_u64().unwrap_or(0),
                    s["analysis_grade"].as_u64().unwrap_or(0),
                    s["earliest"].as_str().unwrap_or("?"),
                    s["latest"].as_str().unwrap_or("?")
                )
            })
            .collect::<Vec<_>>()
            .join(" ");
    }
    if let Some(rows) = payload["rows"].as_array() {
        if rows.is_empty() {
            return "No matching records in the corpus. That is missing data, not an \
                    absence of the pathogen."
                .into();
        }
        let parts: Vec<String> = rows
            .iter()
            .take(6)
            .map(|r| {
                format!(
                    "{} ({})",
                    r["keys"].as_array().map(|k| k.iter()
                        .filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" "))
                        .unwrap_or_default(),
                    r["n"].as_u64().unwrap_or(0)
                )
            })
            .collect();
        return format!("{}.", parts.join(", "));
    }
    if let Some(recs) = payload["records"].as_array() {
        return format!("{} matching records.", recs.len());
    }
    "No data returned.".into()
}

fn summarise(args: &Value) -> String {
    let Some(obj) = args.as_object() else { return String::new() };
    obj.iter()
        .filter(|(_, v)| !v.is_null())
        .take(4)
        .map(|(k, v)| format!("{k}={}", v.to_string().trim_matches('"')))
        .collect::<Vec<_>>()
        .join(" ")
}

fn result_kind(tool: &str) -> Option<&'static str> {
    match tool {
        "corpus_aggregate" => Some("aggregate"),
        "corpus_search" => Some("search"),
        "screen_divergence" => Some("divergence"),
        _ => None,
    }
}

/// Flattens `$ref`/`$defs` out of a JSON Schema.
///
/// schemars emits a `$defs` block and `$ref` pointers for every nested enum or
/// struct. The MCP spec is fine with that, but Ollama passes tool schemas to
/// the model more or less verbatim and small models do not resolve `$ref` —
/// they see `{"$ref": "#/$defs/ImpreciseDates"}` and have no idea what values
/// are legal. The result is a model that stalls or emits malformed arguments.
///
/// Also drops `$schema` and the long prose descriptions inside nested enums,
/// which together account for most of the payload. Eleven tools came to about
/// 3,300 tokens of schema on every single turn before this.
fn flatten_schema(schema: &Value) -> Value {
    let defs = schema
        .get("$defs")
        .and_then(|d| d.as_object())
        .cloned()
        .unwrap_or_default();
    let mut out = resolve(schema, &defs, 0);
    if let Some(o) = out.as_object_mut() {
        o.remove("$defs");
        o.remove("$schema");
    }
    out
}

fn resolve(v: &Value, defs: &serde_json::Map<String, Value>, depth: usize) -> Value {
    // Guards against a self-referential schema; nothing here nests deeply.
    if depth > 8 {
        return json!({"type": "string"});
    }
    match v {
        Value::Object(o) => {
            if let Some(Value::String(r)) = o.get("$ref") {
                let name = r.rsplit('/').next().unwrap_or_default();
                if let Some(target) = defs.get(name) {
                    return resolve(target, defs, depth + 1);
                }
                return json!({"type": "string"});
            }
            // A `oneOf` of string consts is an enum. Models handle
            // `{"type":"string","enum":[...]}` far better than a list of
            // single-value branches, and it is a fraction of the tokens.
            if let Some(Value::Array(branches)) = o.get("oneOf") {
                let consts: Vec<Value> = branches
                    .iter()
                    .filter_map(|b| b.get("const").cloned())
                    .collect();
                if consts.len() == branches.len() && !consts.is_empty() {
                    let mut e = json!({"type": "string", "enum": consts});
                    if let Some(d) = o.get("description").and_then(|d| d.as_str()) {
                        e["description"] = json!(first_sentence(d));
                    }
                    return e;
                }
            }
            let mut m = serde_json::Map::new();
            for (k, val) in o {
                if k == "$schema" || k == "$defs" {
                    continue;
                }
                if k == "description" {
                    if let Some(d) = val.as_str() {
                        m.insert(k.clone(), json!(first_sentence(d)));
                        continue;
                    }
                }
                m.insert(k.clone(), resolve(val, defs, depth + 1));
            }
            Value::Object(m)
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| resolve(x, defs, depth + 1)).collect()),
        other => other.clone(),
    }
}

/// Field descriptions in this codebase are written for humans reading the
/// source. The model needs the first sentence, not the rationale.
fn first_sentence(s: &str) -> String {
    let flat = s.replace('\n', " ");
    let cut = flat
        .find(". ")
        .map(|i| i + 1)
        .unwrap_or(flat.len())
        .min(180);
    flat[..cut].trim().to_string()
}
