use serde_json::{json, Map, Value};
use sqlx::postgres::{PgPool, PgPoolOptions, PgRow};
use sqlx::Row;

use crate::crypto;

pub fn now_ts() -> String {
    chrono::Utc::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string()
}

pub fn new_id() -> String { uuid::Uuid::now_v7().to_string() }

pub async fn init_pool(raw_url: &str) -> Result<PgPool, sqlx::Error> {
    let url = if raw_url.contains("connect_timeout=") { raw_url.to_string() } else {
        format!("{}{}connect_timeout=5", raw_url, if raw_url.contains('?') { '&' } else { '?' })
    };
    let pool = PgPoolOptions::new().max_connections(10)
        .acquire_timeout(std::time::Duration::from_secs(5))
        .connect(&url).await?;
    migrate(&pool).await?;
    Ok(pool)
}

async fn migrate(pool: &PgPool) -> Result<(), sqlx::Error> {
    let tables = [
        "CREATE TABLE IF NOT EXISTS tenant (id VARCHAR(36) PRIMARY KEY, name VARCHAR(128) NOT NULL, created_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS app_user (id VARCHAR(36) PRIMARY KEY, username VARCHAR(128) NOT NULL, password_hash VARCHAR(128) NOT NULL, salt VARCHAR(64) NOT NULL, created_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS tenant_member (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, user_id VARCHAR(36) NOT NULL, role VARCHAR(16) NOT NULL, created_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS session (token VARCHAR(128) PRIMARY KEY, user_id VARCHAR(36) NOT NULL, tenant_id VARCHAR(36) NOT NULL, expires_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS project (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, name VARCHAR(128) NOT NULL, repo_url VARCHAR(512), local_dir VARCHAR(512), default_branch VARCHAR(128) NOT NULL, webhook_secret VARCHAR(128) NOT NULL, created_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS pipeline (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, project_id VARCHAR(36) NOT NULL, name VARCHAR(128) NOT NULL, trigger_kind VARCHAR(32) NOT NULL, target_kind VARCHAR(16) NOT NULL, target_server VARCHAR(128), steps_json TEXT NOT NULL, toolchain_json TEXT NOT NULL, env_json TEXT NOT NULL, artifacts_json TEXT NOT NULL, enabled BIGINT NOT NULL, created_at VARCHAR(32) NOT NULL, repo_workflow_path VARCHAR(255) NOT NULL DEFAULT '', webhook_branches VARCHAR(255) NOT NULL DEFAULT '')",
        "CREATE TABLE IF NOT EXISTS credential (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, project_id VARCHAR(36), name VARCHAR(128) NOT NULL, kind VARCHAR(32) NOT NULL, ciphertext TEXT NOT NULL, updated_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS build (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, pipeline_id VARCHAR(36) NOT NULL, project_id VARCHAR(36) NOT NULL, commit_sha VARCHAR(128), branch VARCHAR(128), status VARCHAR(24) NOT NULL, trigger_by VARCHAR(128) NOT NULL, params_json TEXT NOT NULL, parent_build_id VARCHAR(36), workdir VARCHAR(512), steps_state TEXT NOT NULL, started_at VARCHAR(32) NOT NULL, finished_at VARCHAR(32), resolved_steps_json TEXT NOT NULL DEFAULT '')",
        "CREATE TABLE IF NOT EXISTS build_log (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, build_id VARCHAR(36) NOT NULL, seq BIGINT NOT NULL, ts VARCHAR(32) NOT NULL, stream VARCHAR(16) NOT NULL, line TEXT NOT NULL)",
        "CREATE TABLE IF NOT EXISTS artifact (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, build_id VARCHAR(36) NOT NULL, name VARCHAR(255) NOT NULL, path VARCHAR(512) NOT NULL, size BIGINT NOT NULL, sha256 VARCHAR(128) NOT NULL, storage VARCHAR(16) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS test_case (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, project_id VARCHAR(36) NOT NULL, suite_name VARCHAR(128) NOT NULL, name VARCHAR(255) NOT NULL, kind VARCHAR(16) NOT NULL, method VARCHAR(16) NOT NULL, path VARCHAR(512) NOT NULL, headers_json TEXT NOT NULL, body TEXT, expected_status BIGINT NOT NULL, expected_contains VARCHAR(512), script TEXT, ai_generated BIGINT NOT NULL, created_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS test_run (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, build_id VARCHAR(36), kind VARCHAR(16) NOT NULL, status VARCHAR(24) NOT NULL, total BIGINT NOT NULL, passed BIGINT NOT NULL, base_url VARCHAR(512), started_at VARCHAR(32) NOT NULL, finished_at VARCHAR(32))",
        "CREATE TABLE IF NOT EXISTS test_result (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, run_id VARCHAR(36) NOT NULL, case_id VARCHAR(36), name VARCHAR(255) NOT NULL, kind VARCHAR(16) NOT NULL, status VARCHAR(24) NOT NULL, duration_ms BIGINT NOT NULL, error TEXT, evidence_path VARCHAR(512), ai_generated BIGINT NOT NULL)",
        "CREATE TABLE IF NOT EXISTS environment (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, project_id VARCHAR(36) NOT NULL, name VARCHAR(128) NOT NULL, env_type VARCHAR(16) NOT NULL, config_json TEXT NOT NULL, created_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS deployment (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, project_id VARCHAR(36) NOT NULL, build_id VARCHAR(36) NOT NULL, environment_id VARCHAR(36) NOT NULL, status VARCHAR(24) NOT NULL, strategy VARCHAR(32) NOT NULL, rollback_of VARCHAR(36), deployed_by VARCHAR(128) NOT NULL, approved_by VARCHAR(128), error TEXT, health_json TEXT, created_at VARCHAR(32) NOT NULL, finished_at VARCHAR(32))",
        "CREATE TABLE IF NOT EXISTS alert_rule (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, name VARCHAR(128) NOT NULL, event VARCHAR(64) NOT NULL, channel VARCHAR(32) NOT NULL, target VARCHAR(512) NOT NULL, enabled BIGINT NOT NULL, created_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS alert_delivery (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, rule_id VARCHAR(36), event VARCHAR(64) NOT NULL, channel VARCHAR(32) NOT NULL, status VARCHAR(24) NOT NULL, detail TEXT, ts VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS audit_log (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, ts VARCHAR(32) NOT NULL, actor VARCHAR(128) NOT NULL, action VARCHAR(64) NOT NULL, target_type VARCHAR(64) NOT NULL, target_id VARCHAR(128) NOT NULL, result VARCHAR(16) NOT NULL, detail TEXT NOT NULL)",
        "CREATE TABLE IF NOT EXISTS schedule_job (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, name VARCHAR(128) NOT NULL, job_type VARCHAR(16) NOT NULL, pipeline_id VARCHAR(36), branch VARCHAR(128) NOT NULL, script TEXT NOT NULL, params_json TEXT NOT NULL, cron_expr VARCHAR(64) NOT NULL, enabled BIGINT NOT NULL, next_run_at VARCHAR(32), last_run_at VARCHAR(32), created_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS job_run (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, job_id VARCHAR(36) NOT NULL, job_type VARCHAR(16) NOT NULL, job_name VARCHAR(128) NOT NULL, ref_id VARCHAR(36), trigger_by VARCHAR(128) NOT NULL, status VARCHAR(24) NOT NULL, command TEXT NOT NULL, log TEXT NOT NULL, started_at VARCHAR(32) NOT NULL, finished_at VARCHAR(32))",
        "CREATE TABLE IF NOT EXISTS trigger_token (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, name VARCHAR(128) NOT NULL, token_hash VARCHAR(128) NOT NULL, hint VARCHAR(64) NOT NULL, created_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS server (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, name VARCHAR(128) NOT NULL, protocol VARCHAR(16) NOT NULL, host VARCHAR(255) NOT NULL, port BIGINT NOT NULL, username VARCHAR(128) NOT NULL, password_ciphertext TEXT NOT NULL, remote_dir VARCHAR(512) NOT NULL DEFAULT '', created_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS toolchain_install (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, tool VARCHAR(16) NOT NULL, path VARCHAR(512) NOT NULL, created_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS toolchain_type (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, key VARCHAR(32) NOT NULL, label VARCHAR(64) NOT NULL, bin VARCHAR(128) NOT NULL, version_args VARCHAR(128) NOT NULL DEFAULT '--version', created_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS workflow_run (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, pipeline_id VARCHAR(36) NOT NULL, project_id VARCHAR(36) NOT NULL, branch VARCHAR(128), trigger_by VARCHAR(128) NOT NULL, params_json TEXT NOT NULL, status VARCHAR(24) NOT NULL, job_count BIGINT NOT NULL DEFAULT 0, created_at VARCHAR(32) NOT NULL, started_at VARCHAR(32), finished_at VARCHAR(32), pipeline_name_snap VARCHAR(255) NOT NULL DEFAULT '', project_name_snap VARCHAR(255) NOT NULL DEFAULT '')",
        "CREATE TABLE IF NOT EXISTS agent (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, name VARCHAR(128) NOT NULL, token_hash VARCHAR(128) NOT NULL, token_hint VARCHAR(32) NOT NULL, status VARCHAR(24) NOT NULL, os VARCHAR(32) NOT NULL DEFAULT '', arch VARCHAR(32) NOT NULL DEFAULT '', hostname VARCHAR(255) NOT NULL DEFAULT '', ip VARCHAR(64) NOT NULL DEFAULT '', agent_version VARCHAR(32) NOT NULL DEFAULT '', labels_json TEXT NOT NULL DEFAULT '[]', security_mode VARCHAR(24) NOT NULL DEFAULT 'full', max_concurrency BIGINT NOT NULL DEFAULT 2, capabilities_json TEXT NOT NULL DEFAULT '{}', last_heartbeat_at VARCHAR(32) NOT NULL DEFAULT '', created_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS agent_enroll_token (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, name VARCHAR(128) NOT NULL, labels_json TEXT NOT NULL DEFAULT '[]', token_hash VARCHAR(128) NOT NULL, expires_at VARCHAR(32) NOT NULL, used_at VARCHAR(32) NOT NULL DEFAULT '', created_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS agent_task (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, agent_id VARCHAR(36) NOT NULL, build_id VARCHAR(36) NOT NULL, step_name VARCHAR(255) NOT NULL DEFAULT '', kind VARCHAR(32) NOT NULL, status VARCHAR(24) NOT NULL, started_at VARCHAR(32) NOT NULL, finished_at VARCHAR(32) NOT NULL DEFAULT '', error TEXT NOT NULL DEFAULT '')",
        "CREATE TABLE IF NOT EXISTS ai_provider (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, name VARCHAR(128) NOT NULL, kind VARCHAR(32) NOT NULL DEFAULT 'openai', base_url VARCHAR(512) NOT NULL, api_key_ciphertext TEXT NOT NULL DEFAULT '', default_model VARCHAR(128) NOT NULL DEFAULT '', models_json TEXT NOT NULL DEFAULT '[]', context_window BIGINT NOT NULL DEFAULT 128000, timeout_secs BIGINT NOT NULL DEFAULT 90, multi_modal BIGINT NOT NULL DEFAULT 0, custom_headers_json TEXT NOT NULL DEFAULT '{}', created_at VARCHAR(32) NOT NULL, updated_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS ai_settings (tenant_id VARCHAR(36) PRIMARY KEY, mode VARCHAR(16) NOT NULL DEFAULT 'api', active_provider_id VARCHAR(36) NOT NULL DEFAULT '', active_model VARCHAR(128) NOT NULL DEFAULT '', local_command VARCHAR(256) NOT NULL DEFAULT '', local_model VARCHAR(128) NOT NULL DEFAULT '', reasoning_effort VARCHAR(32) NOT NULL DEFAULT '', updated_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS ai_chat_session (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, pipeline_id VARCHAR(36) NOT NULL DEFAULT '', project_id VARCHAR(36) NOT NULL DEFAULT '', user_id VARCHAR(36) NOT NULL, title VARCHAR(255) NOT NULL, provider_label VARCHAR(128) NOT NULL DEFAULT '', model VARCHAR(128) NOT NULL DEFAULT '', created_at VARCHAR(32) NOT NULL, updated_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS ai_chat_message (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, session_id VARCHAR(36) NOT NULL, seq BIGINT NOT NULL, role VARCHAR(16) NOT NULL, content TEXT NOT NULL, workflow_yaml TEXT NOT NULL DEFAULT '', dry_run_json TEXT NOT NULL DEFAULT '', trace_id VARCHAR(64) NOT NULL DEFAULT '', created_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS mcp_server_config (tenant_id VARCHAR(36) PRIMARY KEY, enabled BIGINT NOT NULL DEFAULT 0, policy VARCHAR(16) NOT NULL DEFAULT 'readonly', token_hash VARCHAR(128) NOT NULL DEFAULT '', token_ciphertext TEXT NOT NULL DEFAULT '', token_hint VARCHAR(32) NOT NULL DEFAULT '', project_scope VARCHAR(16) NOT NULL DEFAULT 'all', allowed_project_ids_json TEXT NOT NULL DEFAULT '[]', origin_strict BIGINT NOT NULL DEFAULT 1, allowed_origins_json TEXT NOT NULL DEFAULT '[]', updated_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS ai_mcp_call_log (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, kind VARCHAR(16) NOT NULL, trace_id VARCHAR(64) NOT NULL, parent_id VARCHAR(36) NOT NULL DEFAULT '', seq BIGINT NOT NULL DEFAULT 0, direction VARCHAR(16) NOT NULL DEFAULT 'inbound', client VARCHAR(128) NOT NULL DEFAULT '', actor VARCHAR(128) NOT NULL DEFAULT '', target VARCHAR(255) NOT NULL DEFAULT '', action VARCHAR(128) NOT NULL, model VARCHAR(128) NOT NULL DEFAULT '', transport VARCHAR(32) NOT NULL DEFAULT '', status VARCHAR(24) NOT NULL, duration_ms BIGINT NOT NULL DEFAULT 0, input_tokens BIGINT NOT NULL DEFAULT 0, output_tokens BIGINT NOT NULL DEFAULT 0, summary TEXT NOT NULL DEFAULT '', request_detail TEXT NOT NULL DEFAULT '', response_detail TEXT NOT NULL DEFAULT '', ref_run_id VARCHAR(36) NOT NULL DEFAULT '', created_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS call_log_policy (tenant_id VARCHAR(36) PRIMARY KEY, retention_days BIGINT NOT NULL DEFAULT 30, max_entries BIGINT NOT NULL DEFAULT 5000, updated_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS retention_policy (tenant_id VARCHAR(36) PRIMARY KEY, build_retention_days BIGINT NOT NULL DEFAULT 30, max_builds_per_pipeline BIGINT NOT NULL DEFAULT 100, artifact_retention_days BIGINT NOT NULL DEFAULT 14, enabled BIGINT NOT NULL DEFAULT 1, last_run_at VARCHAR(32) NOT NULL DEFAULT '', last_summary TEXT NOT NULL DEFAULT '', updated_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS build_diagnosis (build_id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, trace_id VARCHAR(64) NOT NULL DEFAULT '', model VARCHAR(128) NOT NULL DEFAULT '', category VARCHAR(64) NOT NULL DEFAULT '', summary TEXT NOT NULL DEFAULT '', root_cause TEXT NOT NULL DEFAULT '', suggestions_json TEXT NOT NULL DEFAULT '[]', raw_markdown TEXT NOT NULL DEFAULT '', created_by VARCHAR(128) NOT NULL DEFAULT '', created_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS smtp_config (tenant_id VARCHAR(36) PRIMARY KEY, enabled BIGINT NOT NULL DEFAULT 0, host VARCHAR(255) NOT NULL DEFAULT '', port BIGINT NOT NULL DEFAULT 587, security VARCHAR(16) NOT NULL DEFAULT 'starttls', username VARCHAR(255) NOT NULL DEFAULT '', password_ciphertext TEXT NOT NULL DEFAULT '', from_addr VARCHAR(255) NOT NULL DEFAULT '', from_name VARCHAR(128) NOT NULL DEFAULT 'KunAIFlow', updated_at VARCHAR(32) NOT NULL DEFAULT '')",
        "CREATE TABLE IF NOT EXISTS monitor_target (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, project_id VARCHAR(36) NOT NULL DEFAULT '', environment_id VARCHAR(36) NOT NULL DEFAULT '', name VARCHAR(128) NOT NULL, kind VARCHAR(16) NOT NULL DEFAULT 'http', target VARCHAR(512) NOT NULL, method VARCHAR(16) NOT NULL DEFAULT 'GET', expected_status BIGINT NOT NULL DEFAULT 200, expected_contains VARCHAR(512) NOT NULL DEFAULT '', interval_secs BIGINT NOT NULL DEFAULT 60, timeout_secs BIGINT NOT NULL DEFAULT 10, fail_threshold BIGINT NOT NULL DEFAULT 2, enabled BIGINT NOT NULL DEFAULT 1, status VARCHAR(16) NOT NULL DEFAULT 'unknown', consecutive_fails BIGINT NOT NULL DEFAULT 0, last_latency_ms BIGINT NOT NULL DEFAULT 0, last_status_code BIGINT NOT NULL DEFAULT 0, last_error TEXT NOT NULL DEFAULT '', last_checked_at VARCHAR(32) NOT NULL DEFAULT '', created_at VARCHAR(32) NOT NULL, updated_at VARCHAR(32) NOT NULL)",
        "CREATE TABLE IF NOT EXISTS monitor_check (id VARCHAR(36) PRIMARY KEY, tenant_id VARCHAR(36) NOT NULL, monitor_id VARCHAR(36) NOT NULL, ok BIGINT NOT NULL, status_code BIGINT NOT NULL DEFAULT 0, latency_ms BIGINT NOT NULL DEFAULT 0, error TEXT NOT NULL DEFAULT '', checked_at VARCHAR(32) NOT NULL)",
    ];
    for t in tables {
        sqlx::query(t).execute(pool).await?;
    }
    for idx in [
        "CREATE INDEX IF NOT EXISTS idx_build_tenant ON build (tenant_id, started_at)",
        "CREATE INDEX IF NOT EXISTS idx_build_log ON build_log (build_id, seq)",
        "CREATE INDEX IF NOT EXISTS idx_audit_tenant ON audit_log (tenant_id, ts)",
        "CREATE INDEX IF NOT EXISTS idx_agent_tenant ON agent (tenant_id, status)",
        "CREATE INDEX IF NOT EXISTS idx_ai_provider_tenant ON ai_provider (tenant_id, created_at)",
        "CREATE INDEX IF NOT EXISTS idx_ai_chat_session_tenant ON ai_chat_session (tenant_id, pipeline_id, updated_at)",
        "CREATE INDEX IF NOT EXISTS idx_ai_chat_message_session ON ai_chat_message (session_id, seq)",
        "CREATE INDEX IF NOT EXISTS idx_call_log_tenant_kind ON ai_mcp_call_log (tenant_id, kind, created_at DESC)",
        "CREATE INDEX IF NOT EXISTS idx_call_log_trace ON ai_mcp_call_log (tenant_id, kind, trace_id, created_at ASC)",
        "CREATE INDEX IF NOT EXISTS idx_mcp_cfg_token_hash ON mcp_server_config (token_hash)",
        "CREATE INDEX IF NOT EXISTS idx_workflow_run_conc ON workflow_run (tenant_id, concurrency_key, status)",
        "CREATE INDEX IF NOT EXISTS idx_monitor_target_tenant ON monitor_target (tenant_id, enabled)",
        "CREATE INDEX IF NOT EXISTS idx_monitor_check_mon ON monitor_check (monitor_id, checked_at DESC)",
        "CREATE INDEX IF NOT EXISTS idx_approval_gate_status ON approval_gate (status, created_at DESC)",
        "CREATE INDEX IF NOT EXISTS idx_deployment_tenant_status ON deployment (tenant_id, status, created_at DESC)",
    ] {
        let _ = sqlx::query(idx).execute(pool).await;
    }
    for alter in [
        "ALTER TABLE pipeline ADD COLUMN IF NOT EXISTS repo_workflow_path VARCHAR(255) NOT NULL DEFAULT ''",
        "ALTER TABLE build ADD COLUMN IF NOT EXISTS resolved_steps_json TEXT NOT NULL DEFAULT ''",
        "ALTER TABLE project ADD COLUMN IF NOT EXISTS git_cred_id VARCHAR(36) NOT NULL DEFAULT ''",
        "ALTER TABLE project ADD COLUMN IF NOT EXISTS note TEXT NOT NULL DEFAULT ''",
        "ALTER TABLE build ADD COLUMN IF NOT EXISTS pipeline_name_snap VARCHAR(255) NOT NULL DEFAULT ''",
        "ALTER TABLE build ADD COLUMN IF NOT EXISTS project_name_snap VARCHAR(255) NOT NULL DEFAULT ''",
        "ALTER TABLE build ADD COLUMN IF NOT EXISTS target_kind_snap VARCHAR(16) NOT NULL DEFAULT ''",
        "ALTER TABLE pipeline ADD COLUMN IF NOT EXISTS jobs_json TEXT NOT NULL DEFAULT ''",
        "ALTER TABLE pipeline ADD COLUMN IF NOT EXISTS inputs_json TEXT NOT NULL DEFAULT '[]'",
        "ALTER TABLE build ADD COLUMN IF NOT EXISTS run_id VARCHAR(36) NOT NULL DEFAULT ''",
        "ALTER TABLE build ADD COLUMN IF NOT EXISTS job_key VARCHAR(128) NOT NULL DEFAULT ''",
        "ALTER TABLE build ADD COLUMN IF NOT EXISTS job_name VARCHAR(128) NOT NULL DEFAULT ''",
        "ALTER TABLE build ADD COLUMN IF NOT EXISTS job_def_json TEXT NOT NULL DEFAULT ''",
        "ALTER TABLE build_log ADD COLUMN IF NOT EXISTS step_name VARCHAR(255) NOT NULL DEFAULT ''",
        "CREATE TABLE IF NOT EXISTS approval_gate (build_id VARCHAR(36) NOT NULL, step_index BIGINT NOT NULL, status VARCHAR(24) NOT NULL, approver VARCHAR(128), created_at VARCHAR(32) NOT NULL, decided_at VARCHAR(32), required_approvers TEXT NOT NULL DEFAULT '[]', PRIMARY KEY (build_id, step_index))",
        "ALTER TABLE approval_gate ADD COLUMN IF NOT EXISTS required_approvers TEXT NOT NULL DEFAULT '[]'",
        "ALTER TABLE toolchain_install ADD COLUMN IF NOT EXISTS server_id VARCHAR(36) NOT NULL DEFAULT ''",
        "ALTER TABLE project ADD COLUMN IF NOT EXISTS checkout_mode VARCHAR(16) NOT NULL DEFAULT 'server'",
        "ALTER TABLE ai_chat_message ADD COLUMN IF NOT EXISTS trace_id VARCHAR(64) NOT NULL DEFAULT ''",
        "ALTER TABLE pipeline ADD COLUMN IF NOT EXISTS concurrency_mode VARCHAR(24) NOT NULL DEFAULT 'allow'",
        "ALTER TABLE pipeline ADD COLUMN IF NOT EXISTS concurrency_group VARCHAR(128) NOT NULL DEFAULT ''",
        "ALTER TABLE workflow_run ADD COLUMN IF NOT EXISTS concurrency_key VARCHAR(255) NOT NULL DEFAULT ''",
        "ALTER TABLE workflow_run ADD COLUMN IF NOT EXISTS concurrency_mode VARCHAR(24) NOT NULL DEFAULT 'allow'",
        "ALTER TABLE alert_rule ADD COLUMN IF NOT EXISTS secret_ciphertext TEXT NOT NULL DEFAULT ''",
        "ALTER TABLE agent ADD COLUMN IF NOT EXISTS metrics_json TEXT NOT NULL DEFAULT '{}'",
        "ALTER TABLE pipeline ADD COLUMN IF NOT EXISTS webhook_branches VARCHAR(255) NOT NULL DEFAULT ''",
        "ALTER TABLE approval_gate ADD COLUMN IF NOT EXISTS step_name VARCHAR(255) NOT NULL DEFAULT ''",
        "ALTER TABLE approval_gate ADD COLUMN IF NOT EXISTS timeout_secs BIGINT NOT NULL DEFAULT 86400",
        "ALTER TABLE approval_gate ADD COLUMN IF NOT EXISTS comment TEXT NOT NULL DEFAULT ''",
        "ALTER TABLE deployment ADD COLUMN IF NOT EXISTS approval_comment TEXT NOT NULL DEFAULT ''",
        "ALTER TABLE deployment ADD COLUMN IF NOT EXISTS approved_at VARCHAR(32)",
    ] {
        let _ = sqlx::query(alter).execute(pool).await;
    }
    Ok(())
}

pub async fn seed_admin(pool: &PgPool) -> Result<(), sqlx::Error> {
    let t_exists = sqlx::query("SELECT id FROM tenant WHERE id = $1").bind("default").fetch_optional(pool).await?.is_some();
    if !t_exists {
        sqlx::query("INSERT INTO tenant (id, name, created_at) VALUES ($1, $2, $3)")
            .bind("default").bind("默认团队").bind(now_ts()).execute(pool).await?;
    }
    let u_exists = sqlx::query("SELECT id FROM app_user WHERE username = $1").bind("admin").fetch_optional(pool).await?.is_some();
    if !u_exists {
        let pw = std::env::var("KUNAIFLOW_ADMIN_PASSWORD").unwrap_or_else(|_| "kunaiflow123".into());
        let uid = new_id();
        let salt = hex::encode(rand::random::<[u8; 16]>());
        let hash = crypto::hash_password(&pw, &salt);
        sqlx::query("INSERT INTO app_user (id, username, password_hash, salt, created_at) VALUES ($1, $2, $3, $4, $5)")
            .bind(&uid).bind("admin").bind(hash).bind(salt).bind(now_ts()).execute(pool).await?;
        sqlx::query("INSERT INTO tenant_member (id, tenant_id, user_id, role, created_at) VALUES ($1, $2, $3, $4, $5)")
            .bind(new_id()).bind("default").bind(&uid).bind("admin").bind(now_ts()).execute(pool).await?;
        tracing::warn!("seeded default admin account (username=admin), please change password");
    }
    Ok(())
}

pub fn col_str(row: &PgRow, col: &str) -> String {
    row.try_get::<Option<String>, _>(col).ok().flatten().unwrap_or_default()
}

pub fn col_opt(row: &PgRow, col: &str) -> Option<String> {
    row.try_get::<Option<String>, _>(col).ok().flatten()
}

pub fn col_i64(row: &PgRow, col: &str) -> i64 {
    row.try_get::<i64, _>(col).unwrap_or(0)
}

pub fn row_json(row: &PgRow, cols: &[&str]) -> Value {
    let mut m = Map::new();
    for c in cols {
        if let Ok(v) = row.try_get::<i64, _>(*c) {
            m.insert((*c).into(), json!(v));
        } else if let Ok(v) = row.try_get::<Option<String>, _>(*c) {
            m.insert((*c).into(), match v { Some(s) => Value::String(s), None => Value::Null });
        } else {
            m.insert((*c).into(), Value::Null);
        }
    }
    Value::Object(m)
}

pub fn rows_json(rows: &[PgRow], cols: &[&str]) -> Value { Value::Array(rows.iter().map(|r| row_json(r, cols)).collect()) }

pub async fn audit(pool: &PgPool, tenant_id: &str, actor: &str, action: &str, target_type: &str, target_id: &str, result: &str, detail: &str) {
    let r = sqlx::query("INSERT INTO audit_log (id, tenant_id, ts, actor, action, target_type, target_id, result, detail) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)")
        .bind(new_id()).bind(tenant_id).bind(now_ts()).bind(actor).bind(action).bind(target_type).bind(target_id).bind(result).bind(detail)
        .execute(pool).await;
    if let Err(e) = r { tracing::warn!("audit write failed: {e}"); }
}
