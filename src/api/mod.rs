use axum::{
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{sse::{Event, KeepAlive, Sse}, IntoResponse, Response},
    routing::{delete, get, post, put},
    Json, Router,
};
use futures::Stream;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;
use std::{collections::{BTreeMap, HashMap}, sync::Arc};

use crate::{auth::Auth, crypto, db, engine::{self, Step}, error::{ApiResult, AppError}, state::AppState};


mod approvals;
mod auth_team;
mod builds_runs;
mod deployments_qa;
mod infra_audit;
mod projects_pipelines;

use approvals::*;
use auth_team::*;
use builds_runs::*;
use deployments_qa::*;
use infra_audit::*;
pub(crate) use builds_runs::run_with_jobs;
pub(crate) use projects_pipelines::{evaluate_dry_run, load_pipeline_yaml_for_tenant, trigger_pipeline_run, DryRunReq};
use projects_pipelines::*;

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/webhooks/git/{project_id}", post(webhook_git))
        // auth & tenant
        .route("/api/auth/login", post(login))
        .route("/api/auth/logout", post(logout))
        .route("/api/auth/me", get(me))
        .route("/api/auth/ticket", post(issue_ticket))
        .route("/api/auth/change-password", post(change_password))
        .route("/api/auth/switch-tenant", post(switch_tenant))
        .route("/api/tenants", get(list_tenants).post(create_tenant))
        .route("/api/members", get(list_members).post(add_member))
        .route("/api/members/{user_id}", put(update_member).delete(remove_member))
        // projects & pipelines
        .route("/api/projects", get(list_projects).post(create_project))
        .route("/api/projects/{id}", put(update_project).delete(delete_project))
        .route("/api/projects/{id}/webhook", get(get_project_webhook))
        .route("/api/projects/{id}/branches", get(project_branches))
        .route("/api/git/branches", post(git_remote_branches))
        .route("/api/projects/{id}/repo-workflows", get(repo_workflows))
        .route("/api/projects/{id}/sync-workflows", post(sync_project_workflows))
        .route("/api/servers", get(list_servers).post(create_server))
        .route("/api/servers/{id}", put(update_server).delete(delete_server))
        .route("/api/servers/{id}/test", post(test_server))
        .route("/api/servers/{id}/toolchains", get(server_toolchains))
        .route("/api/agents", get(crate::agent::list_agents))
        .route("/api/agents/enroll-token", post(crate::agent::create_enroll_token))
        .route("/api/agents/{id}", put(crate::agent::update_agent).delete(crate::agent::delete_agent))
        .route("/api/agents/{id}/probe", post(crate::agent::probe_agent))
        .route("/api/agents/{id}/toolchains", get(crate::agent::agent_toolchains))
        .route("/api/agent/register", post(crate::agent::register_agent))
        .route("/api/agent/ws", get(crate::agent::agent_ws))
        .route("/api/agent/tasks/{task_id}/source.tar.gz", get(crate::agent::download_task_source))
        .route("/api/agent/tasks/{task_id}/files", post(crate::agent::upload_task_files).layer(DefaultBodyLimit::max(512 * 1024 * 1024)))
        .route("/api/workflows/dry-run", post(workflow_dry_run))
        .route("/api/builds/{id}/approval", post(decide_step_approval))
        .route("/api/approvals/pending", get(pending_approvals))
        .route("/api/approvals", get(list_approvals))
        .route("/api/approvals/detail", get(get_approval_detail))
        .route("/api/pipelines", get(list_pipelines).post(create_pipeline))
        .route("/api/pipelines/{id}", put(update_pipeline).delete(delete_pipeline))
        .route("/api/pipelines/{id}/run", post(run_pipeline))
        .route("/api/pipelines/{id}/workflow-yaml", get(pipeline_workflow_yaml))
        .route("/api/pipelines/{id}/inputs", get(pipeline_inputs))
        // builds
        .route("/api/builds", get(list_builds))
        .route("/api/runs", get(list_runs))
        .route("/api/runs/{id}", get(get_run))
        .route("/api/runs/{id}/cancel", post(cancel_run))
        .route("/api/builds/{id}", get(get_build))
        .route("/api/builds/{id}/logs/stream", get(stream_logs))
        .route("/api/builds/{id}/cancel", post(cancel_build))
        .route("/api/builds/{id}/retry", post(retry_build))
        .route("/api/builds/{id}/ai-diagnose", get(crate::ai::get_build_diagnosis).post(crate::ai::diagnose_build))
        .route("/api/retention/policy", get(crate::retention::get_policy).put(crate::retention::update_policy))
        .route("/api/retention/run", post(crate::retention::run_cleanup_now))
        .route("/api/artifacts", get(list_artifacts))
        .route("/api/artifacts/{id}/download", get(download_artifact))
        // tests
        .route("/api/test-cases", get(list_test_cases).post(create_test_case))
        .route("/api/test-cases/{id}", put(update_test_case).delete(delete_test_case))
        .route("/api/ai/generate-cases", post(ai_generate_cases))
        // ai settings, providers, local clis & workflow assistant
        .route("/api/ai/settings", get(crate::ai::get_settings).put(crate::ai::update_settings))
        .route("/api/ai/providers", post(crate::ai::create_provider))
        .route("/api/ai/providers/probe", post(crate::ai::probe_provider))
        .route("/api/ai/providers/{id}", put(crate::ai::update_provider).delete(crate::ai::delete_provider))
        .route("/api/ai/providers/{id}/duplicate", post(crate::ai::duplicate_provider))
        .route("/api/ai/local-clis", get(crate::ai::list_local_clis))
        .route("/api/ai/sessions", get(crate::ai::list_sessions).post(crate::ai::create_session))
        .route("/api/ai/sessions/{id}", get(crate::ai::get_session).put(crate::ai::update_session).delete(crate::ai::delete_session))
        .route("/api/ai/workflow/chat", post(crate::ai::workflow_chat))
        .route("/api/ai/workflow/preview", post(crate::ai::workflow_preview))
        .route("/api/test-runs", get(list_test_runs).post(create_test_run))
        .route("/api/test-runs/{id}", get(get_test_run))
        // environments & deployments
        .route("/api/environments", get(list_environments).post(create_environment))
        .route("/api/environments/{id}", put(update_environment).delete(delete_environment))
        .route("/api/deployments", get(list_deployments).post(create_deployment))
        .route("/api/deployments/{id}/approve", post(approve_deployment))
        .route("/api/deployments/{id}/rollback", post(rollback_deployment))
        // targets
        .route("/api/targets", get(list_targets))
        .route("/api/targets/check", post(check_target))
        .route("/api/toolchain-installs", post(add_toolchain_install))
        .route("/api/toolchain-installs/{id}", delete(delete_toolchain_install))
        .route("/api/toolchain-types", get(list_toolchain_types).post(create_toolchain_type))
        .route("/api/toolchain-types/{id}", delete(delete_toolchain_type))
        // credentials
        .route("/api/credentials", get(list_credentials).post(create_credential))
        .route("/api/credentials/{id}", delete(delete_credential))
        // alerts & smtp
        .route("/api/alert-rules", get(list_alert_rules).post(create_alert_rule))
        .route("/api/alert-rules/{id}", put(update_alert_rule).delete(delete_alert_rule))
        .route("/api/alert-rules/{id}/test", post(test_alert_rule))
        .route("/api/alert-deliveries", get(list_alert_deliveries))
        .route("/api/smtp/config", get(crate::notify::get_smtp_config).put(crate::notify::update_smtp_config))
        .route("/api/smtp/test", post(crate::notify::test_smtp_config))
        // synthetic monitors
        .route("/api/monitors", get(crate::monitor::list_monitors).post(crate::monitor::create_monitor))
        .route("/api/monitors/{id}", put(crate::monitor::update_monitor).delete(crate::monitor::delete_monitor))
        .route("/api/monitors/{id}/check", post(crate::monitor::check_monitor_now))
        .route("/api/monitors/{id}/history", get(crate::monitor::monitor_history))
        // audit
        .route("/api/audit", get(list_audit))
        .route("/api/audit/export", get(export_audit))
        // streamable HTTP MCP server & management
        .route(
            "/mcp",
            post(crate::mcp_server::handle_mcp_post)
                .get(crate::mcp_server::handle_mcp_get)
                .delete(crate::mcp_server::handle_mcp_delete)
                .options(crate::mcp_server::handle_mcp_options),
        )
        .route("/api/mcp-server/config", get(crate::mcp_server::get_config).put(crate::mcp_server::update_config))
        .route("/api/mcp-server/rotate-token", post(crate::mcp_server::rotate_token))
        .route("/api/mcp-server/sessions", get(crate::mcp_server::list_sessions))
        .route("/api/mcp-server/sessions/{sid}", delete(crate::mcp_server::kick_session))
        // unified AI / MCP call traces
        .route("/api/call-logs", get(crate::call_logs::list_call_logs).delete(crate::call_logs::clear_call_logs))
        .route("/api/call-logs/trace/{kind}/{trace_id}", get(crate::call_logs::get_trace_timeline))
        .route("/api/call-logs/policy", put(crate::call_logs::update_policy))
        // static SPA
        .merge(crate::scheduler::router())
        .fallback(spa_fallback)
        .with_state(state)
}

async fn healthz() -> Json<Value> { Json(json!({ "status": "ok" })) }


// ─────────────── SPA 静态资源 ───────────────

async fn spa_fallback(State(s): State<Arc<AppState>>, uri: axum::http::Uri) -> Response {
    if uri.path().starts_with("/api/") { return AppError::not_found("API 不存在").into_response(); }
    let rel = uri.path().trim_start_matches('/');
    let candidate = if rel.is_empty() { s.cfg.web_dir.join("index.html") } else { s.cfg.web_dir.join(rel) };
    let canon_root = std::fs::canonicalize(&s.cfg.web_dir);
    let path = if candidate.is_file() {
        if let Ok(cr) = &canon_root {
            if let Ok(cc) = std::fs::canonicalize(&candidate) {
                if cc.starts_with(cr) { cc } else { s.cfg.web_dir.join("index.html") }
            } else { s.cfg.web_dir.join("index.html") }
        } else { candidate }
    } else { s.cfg.web_dir.join("index.html") };
    match tokio::fs::read(&path).await {
        Ok(bytes) => {
            let ct = mime_guess::from_path(&path).first_or_octet_stream().to_string();
            Response::builder().header(header::CONTENT_TYPE, ct).body(Body::from(bytes)).unwrap()
        }
        Err(_) => (StatusCode::NOT_FOUND, "web/dist not found, run npm run build in web/").into_response(),
    }
}



#[cfg(test)]
mod tests {
    use super::*;
    fn auth(role: &str, username: &str) -> Auth {
        Auth { user_id: "u".into(), username: username.into(), tenant_id: "default".into(), role: role.into(), token: String::new(), is_script_token: false }
    }

    #[test]
    fn approval_permission_rules() {
        let list = vec!["alice".to_string()];
        assert!(can_approve_step(&auth("admin", "root"), &list), "管理员始终可审批");
        assert!(can_approve_step(&auth("member", "alice"), &list), "名单内成员可审批");
        assert!(!can_approve_step(&auth("member", "bob"), &list), "名单外成员不可审批");
        assert!(!can_approve_step(&auth("viewer", "alice"), &list), "只读成员即使点名也不可审批");
        assert!(!can_approve_step(&auth("member", "alice"), &[]), "未指定审批人时仅管理员可审批");
        assert!(can_approve_step(&auth("member", "bob"), &["role:member".to_string()]), "role:<角色> 匹配");
    }

    #[test]
    fn concurrency_key_and_mode_rules() {
        assert_eq!(normalize_concurrency_mode(None).unwrap(), "allow");
        assert_eq!(normalize_concurrency_mode(Some("cancel_previous")).unwrap(), "cancel_previous");
        assert_eq!(normalize_concurrency_mode(Some("queue_exclusive")).unwrap(), "queue_exclusive");
        assert!(normalize_concurrency_mode(Some("bogus")).is_err());

        assert_eq!(resolve_concurrency_key("p1", "", "main"), "pl:p1:main");
        assert_eq!(resolve_concurrency_key("p1", "deploy-${branch}", "prod"), "grp:deploy-prod");
        assert_eq!(resolve_concurrency_key("p1", "ci-${{ branch }}", "dev"), "grp:ci-dev");
    }

    #[test]
    fn webhook_ref_filter_matches_branches_tags_and_exclusions() {
        assert!(webhook_ref_matches("", "refs/heads/feature/x", "feature/x"));
        assert!(webhook_ref_matches("main, release/*", "refs/heads/main", "main"));
        assert!(webhook_ref_matches("main, release/*", "refs/heads/release/1.2", "release/1.2"));
        assert!(!webhook_ref_matches("main, release/*", "refs/heads/dev", "dev"));
        assert!(webhook_ref_matches("release/*, !release/wip*", "refs/heads/release/1.0", "release/1.0"));
        assert!(!webhook_ref_matches("release/*, !release/wip*", "refs/heads/release/wip-1", "release/wip-1"));
        assert!(webhook_ref_matches("tag:v*", "refs/tags/v0.2.0", "v0.2.0"));
        assert!(!webhook_ref_matches("tag:v*", "refs/heads/v0.2.0", "v0.2.0"));
        assert!(!webhook_ref_matches("main", "refs/tags/main", "main"));
    }

    #[test]
    fn webhook_multi_platform_signature_verification() {
        use base64::{engine::general_purpose::STANDARD as B64, Engine};
        use hmac::{Hmac, Mac};
        use sha2::Sha256;

        let secret = "my-hook-secret";
        let body = b"{\"ref\":\"refs/heads/main\"}";

        // Gitea / GitCode HMAC hex
        let mut h = HeaderMap::new();
        h.insert("x-gitea-signature", crypto::hmac_sha256_hex(secret.as_bytes(), body).parse().unwrap());
        assert!(verify_webhook_signature(secret, &h, body));

        // Gitee timestamp + HMAC base64
        let ts = "1700000000000";
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(format!("{ts}\n{secret}").as_bytes());
        let gitee_sig = B64.encode(mac.finalize().into_bytes());
        let mut h2 = HeaderMap::new();
        h2.insert("x-gitee-timestamp", ts.parse().unwrap());
        h2.insert("x-gitee-token", gitee_sig.parse().unwrap());
        assert!(verify_webhook_signature(secret, &h2, body));

        // Bad signature rejected
        let mut bad = HeaderMap::new();
        bad.insert("x-gitea-signature", "deadbeef".parse().unwrap());
        assert!(!verify_webhook_signature(secret, &bad, body));
    }
}
