//! Local stdio MCP server (`nexus mcp-local`).
//!
//! Exposes tools that need machine-local filesystem/session state and have
//! no Claude Code custom-tool equivalent (Claude Code has no custom-tool
//! registration hook; MCP is the only path to a new agent-callable tool).
//! nexus-mcp correctly declined to own these
//! since a hosted server has no access to project-local
//! or session-local machine state.
//!
//! - `nexus_headroom_intercept_retrieve`: reads the original uncompressed
//!   content behind a Headroom-compressed tool result, by hash, from the
//!   project-local `.nexus/headroom-cache/<project_id>/<hash>.json` cache
//!   (nexus-oc-plugins' `OriginalStore` format).
//! - `nexus_cost_summary`: registered for tool discovery, but not yet
//!   implemented -- see the doc comment on `cost_summary()` below for why.
//!
//! Speaks MCP's stdio transport: newline-delimited JSON-RPC 2.0 messages,
//! one per line, on stdin/stdout. Must never write anything else to
//! stdout -- any stray byte corrupts the protocol stream for the host
//! (Claude Code) that spawned this process.

use serde_json::{json, Value};
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const SERVER_NAME: &str = "nexus-local-tools";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Run the local MCP server loop until stdin closes (i.e. until the host
/// process terminates this child process).
pub async fn run() -> anyhow::Result<()> {
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();

    while let Some(line) = lines.next_line().await? {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        let request: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue, // malformed line: ignore, keep the connection alive
        };

        // Notifications (no "id") never get a response.
        let Some(id) = request.get("id").cloned() else {
            continue;
        };

        let method = request.get("method").and_then(|m| m.as_str()).unwrap_or("");

        let response = match method {
            "initialize" => handle_initialize(id),
            "tools/list" => handle_tools_list(id),
            "tools/call" => handle_tools_call(id, request.get("params")).await,
            other => error_response(id, -32601, &format!("method not found: {}", other)),
        };

        let mut out = serde_json::to_string(&response)?;
        out.push('\n');
        stdout.write_all(out.as_bytes()).await?;
        stdout.flush().await?;
    }

    Ok(())
}

fn handle_initialize(id: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "protocolVersion": "2024-11-05",
            "capabilities": { "tools": {} },
            "serverInfo": { "name": SERVER_NAME, "version": SERVER_VERSION }
        }
    })
}

fn handle_tools_list(id: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "tools": [
                {
                    "name": "nexus_headroom_intercept_retrieve",
                    "description": "Retrieve the original uncompressed content behind a Headroom-compressed tool result, by content hash. Optionally filter to lines matching a query.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "hash": {
                                "type": "string",
                                "description": "The content hash from the [HEADROOM:v1] header."
                            },
                            "query": {
                                "type": "string",
                                "description": "Optional search query to filter to relevant lines."
                            }
                        },
                        "required": ["hash"]
                    }
                },
                {
                    "name": "nexus_cost_summary",
                    "description": "On-demand markdown cost/spend summary for the current session.",
                    "inputSchema": { "type": "object", "properties": {} }
                }
            ]
        }
    })
}

async fn handle_tools_call(id: Value, params: Option<&Value>) -> Value {
    let Some(params) = params else {
        return error_response(id, -32602, "missing params");
    };
    let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
    let arguments = params.get("arguments").cloned().unwrap_or(json!({}));

    let result = match name {
        "nexus_headroom_intercept_retrieve" => {
            let workspace = std::env::current_dir().unwrap_or_default();
            headroom_intercept_retrieve(&workspace, &arguments).await
        }
        "nexus_cost_summary" => cost_summary().await,
        other => Err(format!("unknown tool: {}", other)),
    };

    match result {
        Ok(text) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "content": [{ "type": "text", "text": text }], "isError": false }
        }),
        Err(msg) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "content": [{ "type": "text", "text": msg }], "isError": true }
        }),
    }
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    })
}

/// `.nexus/headroom-cache/<project_id>/<hash>.json` envelope, per
/// nexus-oc-plugins' `core/headroom-intercept/store.ts` (`OriginalStore`).
#[derive(serde::Deserialize)]
struct HeadroomCacheEntry {
    content: String,
}

/// Validate a content hash: non-empty, bounded length, hex characters only.
/// Guards against path traversal / malformed lookups into the cache
/// directory (mirrors the validation the OpenCode `headroom-intercept`
/// plugin already applies before a cache-file read).
fn valid_hash(hash: &str) -> bool {
    !hash.is_empty() && hash.len() <= 64 && hash.chars().all(|c| c.is_ascii_hexdigit())
}

async fn headroom_intercept_retrieve(
    workspace: &std::path::Path,
    args: &Value,
) -> Result<String, String> {
    let hash = args
        .get("hash")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing required argument: hash".to_string())?;

    if !valid_hash(hash) {
        return Err(format!(
            "invalid hash '{}': expected a hex content hash",
            hash
        ));
    }

    let ws = workspace.to_path_buf();
    let project_id = tokio::task::spawn_blocking(move || current_project_id(&ws))
        .await
        .map_err(|e| e.to_string())??;
    if !nexus_core::config::is_path_component_id(&project_id) {
        return Err(format!("invalid linked project id '{project_id}'"));
    }

    let cache_root = workspace.join(".nexus").join("headroom-cache");
    let cache_dir = cache_root.join(&project_id);
    let cache_path: PathBuf = cache_dir.join(format!("{}.json", hash));
    // Only the linked project's own cache: no symlink out of it (into
    // another project's cache or elsewhere).
    // The cache root itself is anchored in the workspace (not linked out
    // of it or into .git).
    let confined = match (
        std::fs::canonicalize(workspace),
        std::fs::canonicalize(&cache_root),
        std::fs::canonicalize(&cache_dir),
        std::fs::canonicalize(&cache_path),
    ) {
        (Ok(ws), Ok(root), Ok(dir), Ok(file)) => {
            root == ws.join(".nexus").join("headroom-cache")
                && dir == root.join(&project_id)
                && file.parent() == Some(dir.as_path())
        }
        _ => false,
    };
    if !confined {
        return Err(format!("no cached content for hash '{hash}'"));
    }

    let raw = tokio::fs::read_to_string(&cache_path)
        .await
        .map_err(|e| format!("no cached content for hash '{}': {}", hash, e))?;

    let entry: HeadroomCacheEntry = serde_json::from_str(&raw)
        .map_err(|e| format!("cache entry for hash '{}' is malformed: {}", hash, e))?;

    let content = match args.get("query").and_then(|v| v.as_str()) {
        Some(query) if !query.is_empty() => {
            let needle = query.to_lowercase();
            let filtered: Vec<&str> = entry
                .content
                .lines()
                .filter(|line| line.to_lowercase().contains(&needle))
                .collect();
            if filtered.is_empty() {
                entry.content
            } else {
                filtered.join("\n")
            }
        }
        _ => entry.content,
    };

    Ok(content)
}

fn current_project_id(workspace: &std::path::Path) -> Result<String, String> {
    nexus_core::config::load_linked_project(Some(workspace))
        .map_err(|e| format!("could not resolve linked project: {}", e))?
        .map(|p| p.id)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| {
            "no project linked in this workspace (.nexus/config.toml has no [project] section)"
                .to_string()
        })
}

/// `nexus_cost_summary`: on-demand markdown cost/spend summary for the
/// current session, queried live from Helicone (there is no local file with real cost data --
/// `.nexus/cost-control-state.json` only tracks debounce bookkeeping --
/// the actual numbers come from a direct Helicone API call, per the exact
/// spec nexus-oc-plugins' `core/cost-control/helicone.ts` uses).
///
/// Degrades gracefully (returns an honest message, never an error) when
/// `HELICONE_API_KEY` or a session ID is not available in this process's
/// environment -- `HELICONE_API_KEY` is an optional plugin prerequisite,
/// and a missing session ID just means there is nothing to summarize yet.
async fn cost_summary() -> Result<String, String> {
    let api_key = std::env::var("HELICONE_API_KEY")
        .ok()
        .filter(|s| !s.is_empty());
    let session_id = std::env::var("HELICONE_SESSION_ID")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::env::var("NEXUS_SESSION_ID")
                .ok()
                .filter(|s| !s.is_empty())
        });
    cost_summary_with(
        HELICONE_API,
        HELICONE_TIMEOUT,
        api_key.as_deref(),
        session_id.as_deref(),
    )
    .await
}

const HELICONE_API: &str = "https://api.helicone.ai";

/// Limit for the whole request, answer included. The local MCP server handles
/// one call after the other, so a stalled one would block them all.
const HELICONE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// The most rows the API returns for one query.
const HELICONE_ROWS: usize = 1000;

/// The query for the requests of one session. Custom properties are only
/// filtered inside `request_response_rmt`; anywhere else the API rejects the
/// filter or finds nothing.
fn cost_query(session_id: &str) -> Value {
    json!({
        "filter": {
            "request_response_rmt": {
                "properties": { "Helicone-Session-Id": { "equals": session_id } }
            }
        },
        "limit": HELICONE_ROWS,
        "offset": 0,
        "sort": { "created_at": "desc" }
    })
}

/// Testable core of `nexus_cost_summary`, with credentials injected rather
/// than read from the process environment (avoids mutating global env vars
/// from tests, which would race under parallel test execution).
async fn cost_summary_with(
    base_url: &str,
    timeout: std::time::Duration,
    api_key: Option<&str>,
    session_id: Option<&str>,
) -> Result<String, String> {
    let Some(api_key) = api_key else {
        return Ok(
            "Cost summary is not available: HELICONE_API_KEY is not set in this \
process's environment. This is an optional Nexus plugin prerequisite -- set it in \
`.env.nexus.local` (or wherever `nexus-local-tools` inherits its environment from) \
to enable cost/spend queries."
                .to_string(),
        );
    };
    let Some(session_id) = session_id else {
        return Ok(
            "Cost summary is not available: no Helicone/Nexus session ID found in \
this process's environment (HELICONE_SESSION_ID or NEXUS_SESSION_ID)."
                .to_string(),
        );
    };

    let client = reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| format!("could not build an HTTP client: {}", e))?;
    let mut resp = client
        .post(format!("{base_url}/v1/request/query-clickhouse"))
        .bearer_auth(api_key)
        .json(&cost_query(session_id))
        .send()
        .await
        .map_err(|e| format!("Helicone API request failed: {}", e))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = nexus_core::api::read_bounded_text(&mut resp)
            .await
            .unwrap_or_default();
        return Err(format!("Helicone API returned {}: {}", status, text));
    }

    let body = nexus_core::api::read_bounded_body(&mut resp)
        .await
        .map_err(|e| format!("could not read the Helicone response: {e}"))?;
    let parsed: Value = serde_json::from_slice(&body)
        .map_err(|e| format!("could not parse Helicone response: {}", e))?;

    let data = parsed
        .get("data")
        .and_then(|d| d.as_array())
        .cloned()
        .unwrap_or_default();

    Ok(format_cost_summary(session_id, &data))
}

/// Aggregate Helicone request rows (`model`, `prompt_tokens`,
/// `completion_tokens`, `prompt_cache_read_tokens`,
/// `prompt_cache_write_tokens` and `cost` on each row) into a markdown cost/spend summary, grouped by model. Pure and independently
/// testable (no network access).
fn format_cost_summary(session_id: &str, data: &[Value]) -> String {
    if data.is_empty() {
        return format!(
            "No Helicone request data found for session `{}`.",
            session_id
        );
    }

    #[derive(Default)]
    struct ModelTotals {
        requests: u64,
        prompt_tokens: u64,
        completion_tokens: u64,
        cache_read_tokens: u64,
        cache_write_tokens: u64,
        cost: f64,
    }

    let mut per_model: std::collections::BTreeMap<String, ModelTotals> =
        std::collections::BTreeMap::new();
    let mut grand_total = ModelTotals::default();

    for entry in data {
        let model = entry
            .get("model")
            .and_then(|v| v.as_str())
            .filter(|m| !m.is_empty())
            .unwrap_or("unknown")
            .to_string();
        let tokens = |name: &str| entry.get(name).and_then(|v| v.as_u64()).unwrap_or(0);
        let prompt_tokens = tokens("prompt_tokens");
        let completion_tokens = tokens("completion_tokens");
        let cache_read_tokens = tokens("prompt_cache_read_tokens");
        let cache_write_tokens = tokens("prompt_cache_write_tokens");
        let cost = entry.get("cost").and_then(|v| v.as_f64()).unwrap_or(0.0);

        let totals = per_model.entry(model).or_default();
        totals.requests += 1;
        totals.prompt_tokens += prompt_tokens;
        totals.completion_tokens += completion_tokens;
        totals.cache_read_tokens += cache_read_tokens;
        totals.cache_write_tokens += cache_write_tokens;
        totals.cost += cost;

        grand_total.requests += 1;
        grand_total.prompt_tokens += prompt_tokens;
        grand_total.completion_tokens += completion_tokens;
        grand_total.cache_read_tokens += cache_read_tokens;
        grand_total.cache_write_tokens += cache_write_tokens;
        grand_total.cost += cost;
    }

    let mut md = String::new();
    md.push_str(&format!("# Cost Summary (session `{}`)\n\n", session_id));
    md.push_str(&format!("**Total requests:** {}\n\n", grand_total.requests));
    if data.len() >= HELICONE_ROWS {
        md.push_str(&format!(
            "**Incomplete:** only the latest {HELICONE_ROWS} requests are counted.\n\n"
        ));
    }
    md.push_str("| Model | Requests | Prompt tokens | Completion tokens | Cache read | Cache write | Cost (USD) |\n");
    md.push_str("|---|---|---|---|---|---|---|\n");
    for (model, t) in &per_model {
        md.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | ${:.4} |\n",
            model,
            t.requests,
            t.prompt_tokens,
            t.completion_tokens,
            t.cache_read_tokens,
            t.cache_write_tokens,
            t.cost
        ));
    }
    md.push_str(&format!(
        "\n**Totals:** {} prompt tokens, {} completion tokens, {} cache-read tokens, {} cache-write tokens, ${:.4} total cost\n",
        grand_total.prompt_tokens,
        grand_total.completion_tokens,
        grand_total.cache_read_tokens,
        grand_total.cache_write_tokens,
        grand_total.cost
    ));

    md
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_valid_hash_accepts_hex() {
        assert!(valid_hash("24f77d70750d3ce843871aaf"));
        assert!(valid_hash("abcdef0123456789"));
    }

    #[test]
    fn test_valid_hash_rejects_empty() {
        assert!(!valid_hash(""));
    }

    #[test]
    fn test_valid_hash_rejects_non_hex() {
        assert!(!valid_hash("not-a-hash"));
        assert!(!valid_hash("../../../etc/passwd"));
        assert!(!valid_hash("abc/def"));
    }

    #[test]
    fn test_valid_hash_rejects_overlong() {
        let too_long = "a".repeat(65);
        assert!(!valid_hash(&too_long));
    }

    #[test]
    fn test_handle_initialize_shape() {
        let resp = handle_initialize(json!(1));
        assert_eq!(resp["jsonrpc"], "2.0");
        assert_eq!(resp["id"], 1);
        assert_eq!(resp["result"]["serverInfo"]["name"], SERVER_NAME);
        assert!(resp["result"]["capabilities"]["tools"].is_object());
    }

    #[test]
    fn test_handle_tools_list_exposes_both_tools() {
        let resp = handle_tools_list(json!(1));
        let tools = resp["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"nexus_headroom_intercept_retrieve"));
        assert!(names.contains(&"nexus_cost_summary"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_headroom_intercept_retrieve_stays_in_the_project_cache() {
        let tmp = std::env::temp_dir().join(format!(
            "nexus-mcp-local-test-{}-confined",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let root = tmp.join(".nexus").join("headroom-cache");
        std::fs::create_dir_all(root.join("other")).unwrap();
        std::fs::write(
            root.join("other").join("abc123.json"),
            r#"{"hash":"abc123","length":1,"estimatedTokens":1,"storedAt":"x","content":"foreign"}"#,
        )
        .unwrap();
        let config = |id: &str| {
            std::fs::write(
                tmp.join(".nexus").join("config.toml"),
                format!("[project]\nid = \"{id}\"\nname = \"T\"\nslug = \"t\"\n"),
            )
            .unwrap()
        };
        let args = json!({ "hash": "abc123" });
        let get = || headroom_intercept_retrieve(&tmp, &args);
        // An id that is not one component.
        config("../headroom-cache/other");
        assert!(get().await.is_err());
        // The project's cache directory is a symlink to another project's.
        config("mine");
        std::os::unix::fs::symlink(root.join("other"), root.join("mine")).unwrap();
        assert!(get().await.is_err());
        // A cache file symlinked to another project's entry.
        std::fs::remove_file(root.join("mine")).unwrap();
        std::fs::create_dir_all(root.join("mine")).unwrap();
        std::os::unix::fs::symlink(
            root.join("other").join("abc123.json"),
            root.join("mine").join("abc123.json"),
        )
        .unwrap();
        assert!(get().await.is_err());
        // A regular entry is readable; a cache root linked out of the
        // workspace is not.
        std::fs::remove_file(root.join("mine").join("abc123.json")).unwrap();
        std::fs::copy(
            root.join("other").join("abc123.json"),
            root.join("mine").join("abc123.json"),
        )
        .unwrap();
        assert_eq!(get().await.unwrap(), "foreign");
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(outside.path().join("mine")).unwrap();
        std::fs::copy(
            root.join("mine").join("abc123.json"),
            outside.path().join("mine").join("abc123.json"),
        )
        .unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        std::os::unix::fs::symlink(outside.path(), &root).unwrap();
        assert!(get().await.is_err());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn test_headroom_intercept_retrieve_reads_cache_entry() {
        let tmp = std::env::temp_dir().join(format!(
            "nexus-mcp-local-test-{}-{}",
            std::process::id(),
            "retrieve"
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let project_id = "test-project-id";
        let cache_dir = tmp.join(".nexus").join("headroom-cache").join(project_id);
        std::fs::create_dir_all(&cache_dir).unwrap();
        std::fs::write(
            tmp.join(".nexus").join("config.toml"),
            format!(
                "[project]\nid = \"{}\"\nname = \"Test\"\nslug = \"test\"\n",
                project_id
            ),
        )
        .unwrap();
        std::fs::write(
            cache_dir.join("abc123.json"),
            r#"{"hash":"abc123","length":10,"estimatedTokens":5,"storedAt":"2026-01-01T00:00:00Z","content":"line one\nline two matches\nline three"}"#,
        )
        .unwrap();

        let result = headroom_intercept_retrieve(&tmp, &json!({ "hash": "abc123" })).await;

        let _ = std::fs::remove_dir_all(&tmp);

        let content = result.unwrap();
        assert!(content.contains("line one"));
        assert!(content.contains("line two matches"));
    }

    #[tokio::test]
    async fn test_headroom_intercept_retrieve_filters_by_query() {
        let tmp = std::env::temp_dir().join(format!(
            "nexus-mcp-local-test-{}-{}",
            std::process::id(),
            "query"
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let project_id = "test-project-id";
        let cache_dir = tmp.join(".nexus").join("headroom-cache").join(project_id);
        std::fs::create_dir_all(&cache_dir).unwrap();
        std::fs::write(
            tmp.join(".nexus").join("config.toml"),
            format!("[project]\nid = \"{}\"\n", project_id),
        )
        .unwrap();
        std::fs::write(
            cache_dir.join("def456.json"),
            r#"{"hash":"def456","content":"alpha line\nbeta line\ngamma line"}"#,
        )
        .unwrap();

        let result =
            headroom_intercept_retrieve(&tmp, &json!({ "hash": "def456", "query": "beta" })).await;

        let _ = std::fs::remove_dir_all(&tmp);

        let content = result.unwrap();
        assert_eq!(content, "beta line");
    }

    #[tokio::test]
    async fn test_headroom_intercept_retrieve_rejects_invalid_hash() {
        let tmp = std::env::temp_dir();
        let result =
            headroom_intercept_retrieve(&tmp, &json!({ "hash": "../../etc/passwd" })).await;
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("invalid hash"));
    }

    #[tokio::test]
    async fn test_headroom_intercept_retrieve_requires_hash_argument() {
        let tmp = std::env::temp_dir();
        let result = headroom_intercept_retrieve(&tmp, &json!({})).await;
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("missing required argument"));
    }

    #[tokio::test]
    async fn test_cost_summary_missing_api_key_is_honest_not_error() {
        let result = cost_summary_with("", HELICONE_TIMEOUT, None, Some("session-1"))
            .await
            .unwrap();
        assert!(result.contains("HELICONE_API_KEY"));
        assert!(!result.contains("error"));
    }

    #[tokio::test]
    async fn test_cost_summary_missing_session_id_is_honest_not_error() {
        let result = cost_summary_with("", HELICONE_TIMEOUT, Some("key"), None)
            .await
            .unwrap();
        assert!(result.contains("session ID"));
    }

    #[test]
    fn test_format_cost_summary_empty_data() {
        let summary = format_cost_summary("session-1", &[]);
        assert!(summary.contains("No Helicone request data"));
        assert!(summary.contains("session-1"));
    }

    /// Serve one connection: hand the request to `check`, answer with `body`,
    /// or hold the connection open without an answer.
    fn usage_api(body: Option<&'static str>) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut chunk = [0u8; 4096];
            while !seen.ends_with(b"}") {
                let n = conn.read(&mut chunk).unwrap();
                assert!(n > 0, "request ended early");
                seen.extend_from_slice(&chunk[..n]);
            }
            match body {
                Some(body) => write!(
                    conn,
                    "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap(),
                // Until the client gives up.
                None => while conn.read(&mut chunk).is_ok_and(|n| n > 0) {},
            }
            String::from_utf8(seen).unwrap()
        });
        (url, server)
    }

    /// Join without blocking the runtime, which has to close the connection.
    async fn joined(server: std::thread::JoinHandle<String>) -> String {
        tokio::task::spawn_blocking(move || server.join().unwrap())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn test_cost_summary_queries_the_session_and_reads_the_rows() {
        let (url, server) = usage_api(Some(
            r#"{"data":[{"model":"m-1","prompt_tokens":7,"completion_tokens":3,"cost":0.5}],"error":null}"#,
        ));
        let out = cost_summary_with(&url, HELICONE_TIMEOUT, Some("key"), Some("session-9"))
            .await
            .unwrap();
        assert!(
            out.contains("| m-1 | 1 | 7 | 3 | 0 | 0 | $0.5000 |"),
            "{out}"
        );
        let request = joined(server).await;
        assert!(
            request.starts_with("POST /v1/request/query-clickhouse "),
            "{request}"
        );
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(
            body["filter"]["request_response_rmt"]["properties"]["Helicone-Session-Id"]["equals"],
            "session-9"
        );
    }

    #[tokio::test]
    async fn test_cost_summary_gives_up_on_a_stalled_api() {
        let (url, server) = usage_api(None);
        let limit = std::time::Duration::from_millis(300);
        let out = cost_summary_with(&url, limit, Some("key"), Some("s")).await;
        assert!(out.unwrap_err().contains("request failed"));
        joined(server).await;
    }

    #[test]
    fn test_format_cost_summary_says_when_rows_are_missing() {
        let rows = vec![json!({"model": "m", "cost": 0.0}); HELICONE_ROWS];
        assert!(format_cost_summary("s", &rows).contains("**Incomplete:**"));
        assert!(!format_cost_summary("s", &rows[1..]).contains("**Incomplete:**"));
    }

    #[test]
    fn test_format_cost_summary_aggregates_by_model() {
        let data = vec![
            json!({"model": "gpt-4o-mini", "prompt_tokens": 100, "completion_tokens": 50,
                   "prompt_cache_read_tokens": 10, "prompt_cache_write_tokens": 5,
                   "cost": 0.01}),
            json!({"model": "gpt-4o-mini", "prompt_tokens": 200, "completion_tokens": 100,
                   "prompt_cache_read_tokens": 0, "prompt_cache_write_tokens": null,
                   "cost": 0.02}),
            json!({"model": "claude-sonnet-5", "prompt_tokens": 500, "completion_tokens": 300,
                   "cost": 0.15}),
        ];

        let summary = format_cost_summary("session-42", &data);

        assert!(summary.contains("session-42"));
        assert!(summary.contains("**Total requests:** 3"));
        assert!(summary.contains("gpt-4o-mini"));
        assert!(summary.contains("claude-sonnet-5"));
        // gpt-4o-mini totals: 300 prompt, 150 completion, 2 requests, $0.03
        assert!(summary.contains("| gpt-4o-mini | 2 | 300 | 150 | 10 | 5 | $0.0300 |"));
        // claude-sonnet-5: 1 request, no cache tokens (default 0)
        assert!(summary.contains("| claude-sonnet-5 | 1 | 500 | 300 | 0 | 0 | $0.1500 |"));
        // Grand total cost: 0.01 + 0.02 + 0.15 = 0.18
        assert!(summary.contains("$0.1800 total cost"));
    }
}
