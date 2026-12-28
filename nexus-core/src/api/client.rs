//! Nexus API HTTP client.
//!
//! Wraps `reqwest::Client` with Nexus-specific configuration:
//! - HTTPS enforcement
//! - Bearer token authentication
//! - Typed error mapping from HTTP status codes

use reqwest::{StatusCode, Url};
use serde_json::json;
use tracing::debug;

use crate::api::types::{
    ActorAvatarResponse, ActorExportResponse, ActorGetResponse, ActorImportPayload,
    ActorImportResponse, ActorListResponse, AgentFileExportResponse, ApiError, AuthStatus,
    AuthStatusResponse, ClassificationPatchOutcome, ClassificationResponse, CodeSignals,
    CodeSignalsResponse, DirectiveExportResponse, DispatchEventsResponse, DispatchGetResponse,
    DispatchListResponse, FileStatusResponse, IdentityResponse, InferenceTokenInfo,
    InferenceTokenIssueRequest, InferenceTokenResponse, McpPreflightResponse,
    ProjectDetailResponse, ProjectListResponse, ProjectSettingsResponse, RunnerHeartbeatResponse,
    RunnerListResponse, RunnerRegisterRequest, RunnerRegisterResponse, SettingsPatchOutcome,
    SkillExportResponse, SkillListResponse, SyncCheckResponse, SyncFileHash, SyncResponse,
    SyncStatusResponse, TaskListResponse, WorkspaceExportResponse, WorkspaceForkExportResponse,
    WorkspaceForksResponse, WorkspacePushBase, WorkspacePushOutcome,
};
use crate::Error;

/// Largest response body the client accepts (uncompressed), the same cap
/// the server applies to its exports.
pub const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

/// Most rows one `dispatch_inbox` / `dispatch_outbox` call returns.
pub const DISPATCH_LIST_LIMIT: usize = 50;

fn response_too_large() -> Error {
    Error::Api(format!(
        "response exceeds {} MiB; the export is too large",
        MAX_RESPONSE_BYTES / (1024 * 1024)
    ))
}

/// HTTP client for the Nexus API.
#[derive(Clone)]
pub struct NexusClient {
    client: reqwest::Client,
    base_url: String,
    token: Option<String>,
    machine_id: Option<String>,
}

impl std::fmt::Debug for NexusClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NexusClient")
            .field("base_url", &self.base_url)
            .field("token", &self.token.as_ref().map(|_| "[REDACTED]"))
            .field("machine_id", &self.machine_id)
            .finish()
    }
}

/// Whether an avatar may be downloaded from `url`: the API host, one of
/// its subdomains, or the storage CDN.
fn avatar_host_allowed(url: &Url, api_host: &str) -> bool {
    let host = url.host_str().unwrap_or("");
    // HTTPS only; plain HTTP for a local development server.
    let local = matches!(host, "localhost" | "127.0.0.1");
    if !(url.scheme() == "https" || (url.scheme() == "http" && local)) {
        return false;
    }
    !host.is_empty()
        && (host == api_host
            || host.ends_with(&format!(".{api_host}"))
            || host.ends_with(".supabase.co")
            || host.ends_with(".supabase.in"))
}

impl NexusClient {
    /// Create a new Nexus API client.
    ///
    /// Enforces HTTPS for the base URL unless it targets localhost.
    /// The machine identity is read, or created on first use.
    pub fn new(base_url: &str, token: Option<String>) -> Result<Self, Error> {
        let mut client = Self::with_machine_id(base_url, token, None)?;
        client.machine_id = crate::machine::resolve_machine_id().ok();
        Ok(client)
    }

    /// [`NexusClient::new`] with a given machine identity; the stored one is
    /// neither read nor created.
    pub fn with_machine_id(
        base_url: &str,
        token: Option<String>,
        machine_id: Option<String>,
    ) -> Result<Self, Error> {
        // Credentials in the URL would show up in errors and logs; the API
        // authenticates with the bearer token only.
        if crate::secret::url_has_credentials(base_url) {
            return Err(Error::Config(format!(
                "API URL must not contain a user name or password: {}",
                crate::secret::redact_url(base_url)
            )));
        }
        // Allow http for localhost/127.0.0.1 during development
        let is_local = match Url::parse(base_url) {
            Ok(u) => matches!(u.host_str(), Some("localhost") | Some("127.0.0.1")),
            Err(_) => false,
        };
        if !is_local && !base_url.starts_with("https://") {
            return Err(Error::Config(format!(
                "API URL must use HTTPS: {}",
                crate::secret::redact_url(base_url)
            )));
        }

        let client = reqwest::Client::builder()
            .user_agent(format!(
                "{}/{}",
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION")
            ))
            .timeout(std::time::Duration::from_secs(30))
            .connect_timeout(std::time::Duration::from_secs(10))
            // The API closes idle connections after 30 s; dropping them
            // earlier keeps a reused connection from being closed mid-send.
            .pool_idle_timeout(std::time::Duration::from_secs(20))
            .build()?;

        Ok(Self {
            client,
            base_url: base_url.trim_end_matches('/').to_string(),
            token,
            machine_id,
        })
    }

    /// Set or replace the authentication token.
    pub fn set_token(&mut self, token: String) {
        self.token = Some(token);
    }

    /// Check authentication status via the MCP identity endpoint.
    ///
    /// Returns a legacy `AuthStatusResponse` wrapper for backward compatibility
    /// with the login/status commands.
    pub async fn auth_status(&self) -> Result<AuthStatusResponse, Error> {
        let identity: IdentityResponse = self.get("/api/mcp/identity").await?;
        let user = AuthStatus::from(&identity);
        Ok(AuthStatusResponse { user })
    }

    /// Get the full identity response from `GET /api/mcp/identity`.
    ///
    /// Returns user info, platform role, project memberships, and agent assignments.
    pub async fn get_identity(&self) -> Result<IdentityResponse, Error> {
        self.get("/api/mcp/identity").await
    }

    /// Export all enabled skills for a project via `POST /api/mcp/skills`.
    ///
    /// Calls the `sk_export` action on the MCP skills endpoint.
    pub async fn export_skills(&self, project_id: &str) -> Result<SkillExportResponse, Error> {
        let body = json!({
            "action": "sk_export",
            "project_id": project_id
        });
        self.post("/api/mcp/skills", &body).await
    }

    /// List all skills for the current tenant via `POST /api/mcp/skills`.
    ///
    /// Calls the `sk_list` action on the MCP skills endpoint.
    pub async fn list_skills(
        &self,
        status_filter: Option<&[String]>,
        limit: Option<u32>,
    ) -> Result<SkillListResponse, Error> {
        let mut body = json!({ "action": "sk_list" });
        if let Some(statuses) = status_filter {
            body["status_filter"] = json!(statuses);
        }
        if let Some(lim) = limit {
            body["limit"] = json!(lim);
        }
        self.post("/api/mcp/skills", &body).await
    }

    /// Export all enabled directives for a project via `POST /api/mcp/directives`.
    ///
    /// Calls the `directive_export` action on the MCP directives endpoint.
    pub async fn export_directives(
        &self,
        project_id: &str,
    ) -> Result<DirectiveExportResponse, Error> {
        let body = json!({
            "action": "directive_export",
            "project_id": project_id
        });
        self.post("/api/mcp/directives", &body).await
    }

    /// Export all active agent files for a project via `POST /api/mcp/agent-files`.
    ///
    /// Calls the `af_export` action on the MCP agent-files endpoint.
    /// Returns agent files with template variables substituted for the given project.
    pub async fn export_agent_files(
        &self,
        project_id: &str,
    ) -> Result<AgentFileExportResponse, Error> {
        let body = json!({
            "action": "af_export",
            "project_id": project_id
        });
        self.post("/api/mcp/agent-files", &body).await
    }

    /// Import agentic files, directives, and referenced docs into a project.
    ///
    /// Calls `POST /api/mcp/import` with the full import payload.
    pub async fn import(
        &self,
        payload: &crate::api::types::ImportPayload,
    ) -> Result<crate::api::types::ImportResponse, Error> {
        self.post("/api/mcp/import", payload).await
    }

    /// List all projects accessible to the authenticated user.
    pub async fn list_projects(&self) -> Result<ProjectListResponse, Error> {
        self.get("/api/mcp/projects").await
    }

    /// List Dispatches of a project via `POST /api/mcp/dispatches`:
    /// `dispatch_inbox` (target = project) or `dispatch_outbox` (source =
    /// project), filtered by status. The hub returns at most
    /// [`DISPATCH_LIST_LIMIT`] rows and has no cursor.
    pub async fn list_dispatches(
        &self,
        action: &str,
        project_id: &str,
        status_filter: &[&str],
    ) -> Result<DispatchListResponse, Error> {
        let body = json!({
            "action": action,
            "project_id": project_id,
            "status_filter": status_filter,
            "limit": DISPATCH_LIST_LIMIT
        });
        // A read, so one retry is safe when the request did not go through
        // (e.g. a pooled connection closed by the server).
        match self.post("/api/mcp/dispatches", &body).await {
            Err(e) if e.is_transport() => self.post("/api/mcp/dispatches", &body).await,
            other => other,
        }
    }

    /// The projects linked to `project_id` (one hop, readable by the
    /// caller), from the `projects` list of a linked-scope inbox read.
    /// `None` when the hub does not report that list.
    pub async fn linked_project_ids(&self, project_id: &str) -> Result<Option<Vec<String>>, Error> {
        let body = json!({
            "action": "dispatch_inbox",
            "project_id": project_id,
            "project_scope": "linked",
            "limit": 1
        });
        let resp: DispatchListResponse = match self.post("/api/mcp/dispatches", &body).await {
            Err(e) if e.is_transport() => self.post("/api/mcp/dispatches", &body).await,
            other => other,
        }?;
        if resp.projects.is_empty() {
            return Ok(None);
        }
        Ok(Some(
            resp.projects
                .into_iter()
                .filter(|p| p != project_id)
                .collect(),
        ))
    }

    /// One Dispatch with its message authors (`dispatch_get`).
    pub async fn dispatch_get(&self, dispatch_id: &str) -> Result<DispatchGetResponse, Error> {
        let body = json!({ "action": "dispatch_get", "dispatch_id": dispatch_id });
        match self.post("/api/mcp/dispatches", &body).await {
            Err(e) if e.is_transport() => self.post("/api/mcp/dispatches", &body).await,
            other => other,
        }
    }

    /// The Dispatch event feed after `since` (`dispatch_events`). Without
    /// `project_id` a runner token reads all its bound projects.
    pub async fn dispatch_events(
        &self,
        project_id: Option<&str>,
        since: i64,
        limit: u32,
    ) -> Result<DispatchEventsResponse, Error> {
        let mut body = json!({ "action": "dispatch_events", "since": since, "limit": limit });
        if let Some(id) = project_id {
            body["project_id"] = json!(id);
        }
        match self.post("/api/mcp/dispatches", &body).await {
            Err(e) if e.is_transport() => self.post("/api/mcp/dispatches", &body).await,
            other => other,
        }
    }

    /// Register this machine's Dispatch runner (personal access token). The
    /// response carries the runner token once.
    pub async fn runner_register(
        &self,
        request: &RunnerRegisterRequest,
    ) -> Result<RunnerRegisterResponse, Error> {
        let mut body = serde_json::to_value(request)?;
        body["action"] = json!("runner_register");
        self.post("/api/mcp/dispatch-runners", &body).await
    }

    /// Heartbeat with a runner token; `report` holds the optional
    /// `cursors`, `delivered`, `failed`, `errors` and `cli_version`.
    pub async fn runner_heartbeat(
        &self,
        report: serde_json::Value,
    ) -> Result<RunnerHeartbeatResponse, Error> {
        let mut body = report;
        body["action"] = json!("runner_heartbeat");
        self.post("/api/mcp/dispatch-runners", &body).await
    }

    /// The caller's runners (personal access token).
    pub async fn runner_list(&self) -> Result<RunnerListResponse, Error> {
        self.post(
            "/api/mcp/dispatch-runners",
            &json!({ "action": "runner_list" }),
        )
        .await
    }

    /// `runner_pause`, `runner_resume` or `runner_revoke`; with a runner
    /// token `runner_id` may be omitted (the runner itself).
    pub async fn runner_control(
        &self,
        action: &str,
        runner_id: Option<&str>,
    ) -> Result<serde_json::Value, Error> {
        let mut body = json!({ "action": action });
        if let Some(id) = runner_id {
            body["runner_id"] = json!(id);
        }
        self.post("/api/mcp/dispatch-runners", &body).await
    }

    /// List tasks for a project via `POST /api/mcp/tasks` with `task_list` action.
    ///
    /// By default fetches open/in-progress/blocked tasks (non-terminal).
    /// Pass `status_filter` to override.
    pub async fn list_tasks(
        &self,
        project_id: &str,
        status_filter: Option<&[&str]>,
    ) -> Result<TaskListResponse, Error> {
        let mut body = json!({
            "action": "task_list",
            "project_id": project_id,
            "limit": 100
        });
        if let Some(statuses) = status_filter {
            body["status_filter"] = json!(statuses);
        }
        self.post("/api/mcp/tasks", &body).await
    }

    /// Get a single project by ID to validate access.
    pub async fn get_project(&self, project_id: &str) -> Result<ProjectDetailResponse, Error> {
        let path = format!("/api/mcp/projects/{}", project_id);
        self.get(&path).await
    }

    /// Send the repository's code signals (marker files, extension counts)
    /// so the hub can suggest project improvements.
    pub async fn report_code_signals(
        &self,
        project_id: &str,
        signals: &CodeSignals,
    ) -> Result<CodeSignalsResponse, Error> {
        let path = format!("/api/mcp/projects/{}/code-signals", project_id);
        self.post(&path, signals).await
    }

    /// Live-verify MCP preflight state for a project: reachability, auth
    /// validity, and which plugins (e.g. "headroom") are enabled server-side.
    /// This is the same endpoint the `nexus-headroom-intercept` OpenCode
    /// plugin calls at load time to gate transform-mode compression.
    pub async fn mcp_preflight(&self, project_id: &str) -> Result<McpPreflightResponse, Error> {
        let path = format!("/api/mcp/projects/{}/preflight", project_id);
        self.get(&path).await
    }

    /// Export composed workspace files for a project via `POST /api/mcp/workspace-files`.
    ///
    /// Calls the `wf_export` action. Returns the merged devbox.json + scripts
    /// with template variables substituted and S3 content resolved.
    /// **Legacy v1**: kept for backward compatibility.
    pub async fn export_workspace(
        &self,
        project_id: &str,
    ) -> Result<WorkspaceExportResponse, Error> {
        let body = json!({
            "action": "wf_export",
            "project_id": project_id
        });
        self.post("/api/mcp/workspace-files", &body).await
    }

    // -- Workspace v2 (Blueprint + Fork) ------------------------------------

    /// Export workspace files via MCP-authenticated `ws_export` action.
    /// This is the preferred method: uses PAT auth via `/api/mcp/agent-files`.
    pub async fn export_workspace_mcp(
        &self,
        project_id: &str,
    ) -> Result<WorkspaceForkExportResponse, Error> {
        let body = json!({
            "action": "ws_export",
            "project_id": project_id
        });
        self.post("/api/mcp/agent-files", &body).await
    }

    /// List workspace forks for a project.
    /// NOTE: This endpoint uses session-auth and may fail with PAT tokens.
    /// Prefer `export_workspace_mcp` instead.
    pub async fn list_workspace_forks(
        &self,
        project_id: &str,
    ) -> Result<WorkspaceForksResponse, Error> {
        let path = format!("/api/projects/{}/workspace-forks", project_id);
        self.get(&path).await
    }

    /// Export a single workspace fork for CLI consumption.
    pub async fn export_workspace_fork(
        &self,
        project_id: &str,
        fork_id: &str,
    ) -> Result<WorkspaceForkExportResponse, Error> {
        let path = format!(
            "/api/projects/{}/workspace-forks/{}/export",
            project_id, fork_id
        );
        self.post(&path, &json!({})).await
    }

    // -- Actors ---------------------------------------------------------------

    /// List actors assigned to a project via `POST /api/mcp/actors`.
    ///
    /// Calls the `actor_list` action.
    pub async fn list_actors(&self, project_id: &str) -> Result<ActorListResponse, Error> {
        let body = json!({
            "action": "actor_list",
            "project_id": project_id
        });
        self.post("/api/mcp/actors", &body).await
    }

    /// Get a single actor profile via `POST /api/mcp/actors`.
    ///
    /// Calls the `actor_get` action. Accepts slug or UUID.
    pub async fn get_actor(
        &self,
        project_id: &str,
        actor_slug: &str,
    ) -> Result<ActorGetResponse, Error> {
        let body = json!({
            "action": "actor_get",
            "project_id": project_id,
            "actor_slug": actor_slug
        });
        self.post("/api/mcp/actors", &body).await
    }

    /// Trigger avatar regeneration for an actor via `POST /api/mcp/actors`.
    ///
    /// Calls the `actor_avatar_generate` action.
    pub async fn generate_actor_avatar(
        &self,
        project_id: &str,
        actor_slug: &str,
    ) -> Result<ActorAvatarResponse, Error> {
        let body = json!({
            "action": "actor_avatar_generate",
            "project_id": project_id,
            "actor_slug": actor_slug
        });
        self.post("/api/mcp/actors", &body).await
    }

    /// Reset actor avatar to DiceBear default via `POST /api/mcp/actors`.
    ///
    /// Calls the `actor_avatar_reset` action.
    pub async fn reset_actor_avatar(
        &self,
        project_id: &str,
        actor_slug: &str,
    ) -> Result<ActorAvatarResponse, Error> {
        let body = json!({
            "action": "actor_avatar_reset",
            "project_id": project_id,
            "actor_slug": actor_slug
        });
        self.post("/api/mcp/actors", &body).await
    }

    /// Download an actor avatar SVG from the provided URL.
    ///
    /// Returns the SVG content as bytes. Used by `nexus pull --with-actor-assets`.
    /// Only allows downloads from the same host as the configured API base URL.
    pub async fn download_actor_avatar(&self, url: &str) -> Result<Vec<u8>, Error> {
        // Validate URL domain matches the API host to prevent SSRF
        let (Ok(avatar_url), Ok(api_url)) = (Url::parse(url), Url::parse(&self.base_url)) else {
            return Err(Error::Api(format!("Invalid avatar URL: {}", url)));
        };
        let api_host = api_url.host_str().unwrap_or("").to_string();
        if !avatar_host_allowed(&avatar_url, &api_host) {
            return Err(Error::Api(format!(
                "Avatar URL host '{}' not allowed (expected '{}')",
                avatar_url.host_str().unwrap_or(""),
                api_host
            )));
        }
        // Every redirect target passes the same host check; the shared
        // client would follow any redirect.
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .connect_timeout(std::time::Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                // `previous()` already holds the current URL: five hops.
                if attempt.previous().len() > 5 {
                    attempt.error("too many avatar redirects")
                } else if avatar_host_allowed(attempt.url(), &api_host) {
                    attempt.follow()
                } else {
                    attempt.error("avatar redirect to a host that is not allowed")
                }
            }))
            .build()?;
        let mut resp = client.get(url).send().await?;
        if !resp.status().is_success() {
            return Err(Error::Api(format!(
                "Avatar download failed: HTTP {}",
                resp.status()
            )));
        }
        read_bounded_body(&mut resp).await
    }

    /// Import actor profiles into the Actor Registry via `POST /api/mcp/actors`.
    ///
    /// Calls the `actor_import` action.
    pub async fn import_actors(
        &self,
        payload: &ActorImportPayload,
    ) -> Result<ActorImportResponse, Error> {
        self.post("/api/mcp/actors", payload).await
    }

    /// Export actor configuration for a target format via `POST /api/mcp/actors`.
    ///
    /// Calls the `actor_export` action. Target: "opencode" for the opencode.json
    /// agent section, "claude" for Claude Code subagents and lane actors.
    pub async fn export_actors(
        &self,
        project_id: &str,
        target: &str,
    ) -> Result<ActorExportResponse, Error> {
        let body = json!({
            "action": "actor_export",
            "project_id": project_id,
            "target": target
        });
        self.post("/api/mcp/actors", &body).await
    }

    // -- Sync protocol -------------------------------------------

    /// Check sync status by comparing local file hashes against the platform.
    ///
    /// Calls `af_sync_check` action on the MCP agent-files endpoint.
    pub async fn sync_check(
        &self,
        project_id: &str,
        files: &[SyncFileHash],
    ) -> Result<SyncCheckResponse, Error> {
        let body = json!({
            "action": "af_sync_check",
            "project_id": project_id,
            "files": files
        });
        self.post("/api/mcp/agent-files", &body).await
    }

    /// Push or pull a single file via the sync protocol.
    ///
    /// Calls `af_sync` action on the MCP agent-files endpoint.
    /// Direction: "push" (local → remote) or "pull" (remote → local).
    pub async fn sync_file(
        &self,
        project_id: &str,
        file_key: &str,
        direction: &str,
        body_content: Option<&str>,
        local_hash: Option<&str>,
    ) -> Result<SyncResponse, Error> {
        let mut payload = json!({
            "action": "af_sync",
            "project_id": project_id,
            "file_key": file_key,
            "direction": direction
        });
        if let Some(content) = body_content {
            payload["local_body"] = json!(content);
        }
        if let Some(hash) = local_hash {
            payload["local_hash"] = json!(hash);
        }
        self.post("/api/mcp/agent-files", &payload).await
    }

    /// Get bulk sync status for all project agent files.
    ///
    /// Calls `af_sync_status` action on the MCP agent-files endpoint.
    pub async fn sync_status(&self, project_id: &str) -> Result<SyncStatusResponse, Error> {
        let body = json!({
            "action": "af_sync_status",
            "project_id": project_id
        });
        self.post("/api/mcp/agent-files", &body).await
    }

    /// List open sessions for a project via `POST /api/mcp/sessions`,
    /// optionally only those of one release line (`X.Y.Z`).
    pub async fn list_sessions(
        &self,
        project_id: &str,
        release_line: Option<&str>,
    ) -> Result<serde_json::Value, Error> {
        let mut body = json!({
            "action": "session_list",
            "project_id": project_id
        });
        if let Some(line) = release_line {
            body["release_line"] = json!(line);
        }
        self.post("/api/mcp/sessions", &body).await
    }

    /// Get a full session (with entries) via `POST /api/mcp/sessions`.
    pub async fn get_session(&self, entity_id: &str) -> Result<serde_json::Value, Error> {
        let body = json!({
            "action": "kb_get",
            "entity_type": "session",
            "entity_id": entity_id,
            "render_mode": "structured"
        });
        self.post("/api/mcp/kb", &body).await
    }

    /// Read the project's backend settings (`nexus env get`).
    pub async fn get_project_settings(
        &self,
        project_id: &str,
    ) -> Result<ProjectSettingsResponse, Error> {
        self.get(&format!("/api/mcp/projects/{}/settings", project_id))
            .await
    }

    /// Change backend settings (`nexus env set`). `set` maps keys to JSON
    /// values (`null` unsets a nullable key). 400/403/409 are returned as
    /// [`SettingsPatchOutcome`] variants rather than errors, since the CLI
    /// acts on each of them.
    pub async fn patch_project_settings(
        &self,
        project_id: &str,
        set: &serde_json::Map<String, serde_json::Value>,
        dry_run: bool,
        expected_revision: Option<&str>,
    ) -> Result<SettingsPatchOutcome, Error> {
        let url = format!("{}/api/mcp/projects/{}/settings", self.base_url, project_id);
        debug!("PATCH {}", url);
        let mut body = json!({ "set": set, "dry_run": dry_run });
        if let Some(rev) = expected_revision {
            body["expected_revision"] = serde_json::Value::String(rev.to_string());
        }
        let mut req = self.client.patch(&url).json(&body);
        if let Some(ref token) = self.token {
            req = req.bearer_auth(token);
        }
        if let Some(ref mid) = self.machine_id {
            req = req.header("X-Nexus-Machine-Id", mid);
        }
        let mut resp = req.send().await?;
        let status = resp.status();
        if status.is_success() {
            return Ok(SettingsPatchOutcome::Applied(Box::new(
                read_bounded_json(&mut resp).await?,
            )));
        }
        let value: serde_json::Value = read_bounded_json(&mut resp).await.unwrap_or_default();
        let error = value
            .get("error")
            .and_then(|e| e.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| format!("HTTP {}", status));
        match status {
            StatusCode::BAD_REQUEST => Ok(SettingsPatchOutcome::Invalid {
                error,
                details: value
                    .get("details")
                    .and_then(|d| d.as_array())
                    .map(|items| {
                        items
                            .iter()
                            .map(|d| {
                                let field = d.get("field").and_then(|f| f.as_str()).unwrap_or("");
                                let msg = d.get("message").and_then(|m| m.as_str()).unwrap_or("");
                                (field.to_string(), msg.to_string())
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            }),
            StatusCode::FORBIDDEN => Ok(SettingsPatchOutcome::Forbidden(error)),
            StatusCode::CONFLICT => Ok(SettingsPatchOutcome::Conflict {
                error,
                revision: value
                    .get("revision")
                    .and_then(|r| r.as_str())
                    .map(str::to_string),
            }),
            StatusCode::UNAUTHORIZED => Err(Error::Unauthorized(error)),
            StatusCode::NOT_FOUND => Err(Error::NotFound(error)),
            _ => Err(Error::Api(error)),
        }
    }

    /// Read the project's confidentiality level, its customer's level and
    /// the effective gateway classification (`nexus classification`).
    pub async fn get_project_classification(
        &self,
        project_id: &str,
    ) -> Result<ClassificationResponse, Error> {
        self.get(&format!("/api/mcp/projects/{}/classification", project_id))
            .await
    }

    /// Plan (`dry_run`) or apply a new project level. `revision` comes from
    /// the read or the plan; 400/403/409/422 are returned as
    /// [`ClassificationPatchOutcome`] variants. With `force` the project
    /// level overrides the customer level (sent as `"force": true`; older
    /// hubs ignore it); without it the customer level is the floor.
    pub async fn patch_project_classification(
        &self,
        project_id: &str,
        level: &str,
        reason: Option<&str>,
        dry_run: bool,
        force: bool,
        revision: &str,
    ) -> Result<ClassificationPatchOutcome, Error> {
        let url = format!(
            "{}/api/mcp/projects/{}/classification",
            self.base_url, project_id
        );
        debug!("PATCH {}", url);
        let mut body = json!({ "level": level, "dry_run": dry_run, "revision": revision });
        if let Some(reason) = reason {
            body["reason"] = serde_json::Value::String(reason.to_string());
        }
        if force {
            body["force"] = serde_json::Value::Bool(true);
        }
        let mut req = self.client.patch(&url).json(&body);
        if let Some(ref token) = self.token {
            req = req.bearer_auth(token);
        }
        if let Some(ref mid) = self.machine_id {
            req = req.header("X-Nexus-Machine-Id", mid);
        }
        let mut resp = req.send().await?;
        let status = resp.status();
        if status.is_success() {
            return Ok(ClassificationPatchOutcome::Done(Box::new(
                read_bounded_json(&mut resp).await?,
            )));
        }
        let value: serde_json::Value = read_bounded_json(&mut resp).await.unwrap_or_default();
        let error = value
            .get("error")
            .and_then(|e| e.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| format!("HTTP {}", status));
        let owner_only = "platform_owner_required";
        if status.is_client_error()
            && (error == owner_only || value.get("code").is_some_and(|c| c == owner_only))
        {
            return Ok(ClassificationPatchOutcome::PlatformOwnerRequired);
        }
        match status {
            StatusCode::BAD_REQUEST => Ok(ClassificationPatchOutcome::Invalid(error)),
            StatusCode::FORBIDDEN => Ok(ClassificationPatchOutcome::Forbidden(error)),
            StatusCode::CONFLICT => Ok(ClassificationPatchOutcome::Conflict(error)),
            StatusCode::UNPROCESSABLE_ENTITY => {
                Ok(ClassificationPatchOutcome::ReasonRequired(error))
            }
            StatusCode::UNAUTHORIZED => Err(Error::Unauthorized(error)),
            StatusCode::NOT_FOUND => Err(Error::NotFound(error)),
            _ => Err(Error::Api(error)),
        }
    }

    /// Send a GET request and deserialize the JSON response.
    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        let url = format!("{}{}", self.base_url, path);
        debug!("GET {}", url);

        let mut req = self.client.get(&url);
        if let Some(ref token) = self.token {
            req = req.bearer_auth(token);
        }
        if let Some(ref mid) = self.machine_id {
            req = req.header("X-Nexus-Machine-Id", mid);
        }

        let resp = req.send().await?;
        self.handle_response(resp).await
    }

    /// Send a POST request with a JSON body and deserialize the response.
    async fn post<T, B>(&self, path: &str, body: &B) -> Result<T, Error>
    where
        T: serde::de::DeserializeOwned,
        B: serde::Serialize,
    {
        let url = format!("{}{}", self.base_url, path);
        debug!("POST {}", url);

        let mut req = self.client.post(&url).json(body);
        if let Some(ref token) = self.token {
            req = req.bearer_auth(token);
        }
        if let Some(ref mid) = self.machine_id {
            req = req.header("X-Nexus-Machine-Id", mid);
        }

        let resp = req.send().await?;
        self.handle_response(resp).await
    }

    /// Send a DELETE request and deserialize the JSON response.
    ///
    /// An empty success body (e.g. `204 No Content`) is read as JSON `null`
    /// here, so endpoints without a body should be requested with a type
    /// that accepts `null`, such as `serde_json::Value` or `Option<T>`.
    async fn delete<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        let url = format!("{}{}", self.base_url, path);
        debug!("DELETE {}", url);

        let mut req = self.client.delete(&url);
        if let Some(ref token) = self.token {
            req = req.bearer_auth(token);
        }
        if let Some(ref mid) = self.machine_id {
            req = req.header("X-Nexus-Machine-Id", mid);
        }

        let resp = req.send().await?;
        self.handle_response_inner(resp, true).await
    }

    /// Map HTTP response status to typed errors or deserialize the body.
    async fn handle_response<T: serde::de::DeserializeOwned>(
        &self,
        resp: reqwest::Response,
    ) -> Result<T, Error> {
        self.handle_response_inner(resp, false).await
    }

    /// `empty_as_null`: an empty success body reads as JSON `null` (DELETE
    /// answers may have no body); elsewhere it stays an error, so an empty
    /// body never passes for a valid empty result.
    async fn handle_response_inner<T: serde::de::DeserializeOwned>(
        &self,
        mut resp: reqwest::Response,
        empty_as_null: bool,
    ) -> Result<T, Error> {
        let status = resp.status();

        if status.is_success() {
            let body = read_bounded_body(&mut resp).await?;
            let bytes: &[u8] = if body.is_empty() && empty_as_null {
                b"null"
            } else {
                &body
            };
            return serde_json::from_slice(bytes)
                .map_err(|e| Error::Api(format!("invalid response body: {e}")));
        }
        if status == StatusCode::PAYLOAD_TOO_LARGE {
            return Err(response_too_large());
        }

        // Try to extract a structured error message from the body
        let error_msg = match read_bounded_json::<ApiError>(&mut resp).await {
            Ok(api_err) => api_err.to_string(),
            Err(_) => format!("HTTP {}", status),
        };

        match status {
            StatusCode::UNAUTHORIZED => Err(Error::Unauthorized(error_msg)),
            StatusCode::FORBIDDEN => Err(Error::Forbidden(error_msg)),
            StatusCode::NOT_FOUND => Err(Error::NotFound(error_msg)),
            StatusCode::CONFLICT => Err(Error::Conflict(error_msg)),
            StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT => Err(Error::Unavailable(error_msg)),
            _ => Err(Error::Api(error_msg)),
        }
    }

    /// Push workspace changes (devbox.json + scripts) as a new fork.
    ///
    /// With `base` (the fork of the last pull) the backend refuses the push
    /// when the active fork changed since; that refusal is returned as
    /// [`WorkspacePushOutcome::ForkChanged`]. `force` skips the check.
    pub async fn workspace_push(
        &self,
        project_id: &str,
        devbox_json: Option<serde_json::Value>,
        script_files: Option<std::collections::HashMap<String, String>>,
        fork_name: Option<&str>,
        base: Option<&WorkspacePushBase>,
        force: bool,
    ) -> Result<WorkspacePushOutcome, Error> {
        let payload = workspace_push_payload(
            project_id,
            devbox_json,
            script_files,
            fork_name,
            base,
            force,
        );
        let url = format!("{}/api/mcp/agent-files", self.base_url);
        debug!("POST {}", url);
        let mut req = self.client.post(&url).json(&payload);
        if let Some(ref token) = self.token {
            req = req.bearer_auth(token);
        }
        if let Some(ref mid) = self.machine_id {
            req = req.header("X-Nexus-Machine-Id", mid);
        }
        let resp = req.send().await?;
        if resp.status() != StatusCode::CONFLICT {
            return self
                .handle_response(resp)
                .await
                .map(|r| WorkspacePushOutcome::Pushed(Box::new(r)));
        }
        let mut resp = resp;
        let body = read_bounded_body(&mut resp).await?;
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        let error = value
            .get("error")
            .and_then(|e| e.as_str())
            .unwrap_or("HTTP 409")
            .to_string();
        if value.get("code").and_then(|c| c.as_str()) == Some("workspace_fork_changed") {
            return Ok(WorkspacePushOutcome::ForkChanged {
                error,
                active: value
                    .get("active")
                    .and_then(|a| serde_json::from_value(a.clone()).ok()),
            });
        }
        Err(Error::Conflict(error))
    }

    /// Compare local file hashes against server-side content hashes.
    pub async fn file_status(
        &self,
        project_id: &str,
        local_hashes: std::collections::HashMap<String, String>,
    ) -> Result<FileStatusResponse, Error> {
        let payload = json!({
            "action": "af_status",
            "project_id": project_id,
            "local_hashes": local_hashes,
        });
        self.post("/api/mcp/agent-files", &payload).await
    }

    // -- Project inference tokens (nxs_proj_*) -------------------------------

    /// Issue a new project inference token via
    /// `POST /api/projects/:projectId/inference-tokens`.
    ///
    /// PAT-authenticated. The server enforces `project.manage` membership.
    /// The raw token in the response is returned exactly once.
    pub async fn issue_inference_token(
        &self,
        project_id: &str,
        request: &InferenceTokenIssueRequest,
    ) -> Result<InferenceTokenResponse, Error> {
        let path = format!("/api/projects/{}/inference-tokens", project_id);
        self.post(&path, request).await
    }

    /// Rotate an existing project inference token via
    /// `POST /api/projects/:projectId/inference-tokens/:tokenId`.
    ///
    /// The new token inherits the runtime, capabilities, and ceilings of the
    /// old one. The old token stays valid during an overlapping window until
    /// it is revoked.
    pub async fn rotate_inference_token(
        &self,
        project_id: &str,
        token_id: &str,
    ) -> Result<InferenceTokenResponse, Error> {
        let path = format!("/api/projects/{}/inference-tokens/{}", project_id, token_id);
        self.post(&path, &json!({})).await
    }

    /// Revoke (soft-delete) a project inference token via
    /// `DELETE /api/projects/:projectId/inference-tokens/:tokenId`.
    pub async fn revoke_inference_token(
        &self,
        project_id: &str,
        token_id: &str,
    ) -> Result<(), Error> {
        let path = format!("/api/projects/{}/inference-tokens/{}", project_id, token_id);
        let _: serde_json::Value = self.delete(&path).await?;
        Ok(())
    }

    /// List project inference tokens via
    /// `GET /api/projects/:projectId/inference-tokens`.
    ///
    /// Tolerant of both a bare array response and an object with a `tokens`
    /// field. Never returns raw secrets.
    pub async fn list_inference_tokens(
        &self,
        project_id: &str,
    ) -> Result<Vec<InferenceTokenInfo>, Error> {
        let path = format!("/api/projects/{}/inference-tokens", project_id);
        let value: serde_json::Value = self.get(&path).await?;
        let tokens_value = match value {
            serde_json::Value::Array(_) => value,
            serde_json::Value::Object(ref map) => map
                .get("tokens")
                .cloned()
                .unwrap_or(serde_json::Value::Array(Vec::new())),
            _ => serde_json::Value::Array(Vec::new()),
        };
        let tokens: Vec<InferenceTokenInfo> = serde_json::from_value(tokens_value)?;
        Ok(tokens)
    }
}

/// A response body, refused once it exceeds [`MAX_RESPONSE_BYTES`].
pub async fn read_bounded_body(resp: &mut reqwest::Response) -> Result<Vec<u8>, Error> {
    if resp
        .content_length()
        .is_some_and(|n| n > MAX_RESPONSE_BYTES as u64)
    {
        return Err(response_too_large());
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_RESPONSE_BYTES {
            return Err(response_too_large());
        }
    }
    Ok(body)
}

/// [`read_bounded_body`], decoded as JSON.
async fn read_bounded_json<T: serde::de::DeserializeOwned>(
    resp: &mut reqwest::Response,
) -> Result<T, Error> {
    serde_json::from_slice(&read_bounded_body(resp).await?)
        .map_err(|e| Error::Api(format!("invalid response body: {e}")))
}

/// [`read_bounded_body`] as text; anything but UTF-8 is an error.
pub async fn read_bounded_text(resp: &mut reqwest::Response) -> Result<String, Error> {
    String::from_utf8(read_bounded_body(resp).await?)
        .map_err(|_| Error::Api("the response is not UTF-8 text".into()))
}

/// The `ws_push` request body. Base and force are only sent when set, so
/// a push without them is the request older backends know.
fn workspace_push_payload(
    project_id: &str,
    devbox_json: Option<serde_json::Value>,
    script_files: Option<std::collections::HashMap<String, String>>,
    fork_name: Option<&str>,
    base: Option<&WorkspacePushBase>,
    force: bool,
) -> serde_json::Value {
    let mut payload = json!({
        "action": "ws_push",
        "project_id": project_id,
    });
    if let Some(dj) = devbox_json {
        payload["devbox_json"] = dj;
    }
    if let Some(sf) = script_files {
        payload["script_files"] = serde_json::to_value(sf).unwrap_or_default();
    }
    if let Some(name) = fork_name {
        payload["fork_name"] = serde_json::Value::String(name.to_string());
    }
    if let Some(base) = base {
        payload["base_fork_id"] = serde_json::Value::String(base.fork_id.clone());
        payload["base_revision"] = serde_json::Value::String(base.revision.clone());
    }
    if force {
        payload["force"] = serde_json::Value::Bool(true);
    }
    payload
}

#[cfg(test)]
mod workspace_push_tests {
    use super::*;

    #[test]
    fn test_push_payload_sends_base_and_force_only_when_set() {
        let plain = workspace_push_payload("p", None, None, None, None, false);
        assert!(plain.get("base_fork_id").is_none() && plain.get("force").is_none());
        let base = WorkspacePushBase {
            fork_id: "f".into(),
            revision: "r".into(),
        };
        let full = workspace_push_payload("p", None, None, Some("n"), Some(&base), true);
        assert_eq!(full["base_fork_id"], "f");
        assert_eq!(full["base_revision"], "r");
        assert_eq!(full["force"], true);
        assert_eq!(full["fork_name"], "n");
    }
}
