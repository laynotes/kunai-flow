use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::HashSet, path::Path, sync::Arc};

use crate::{
    auth::Auth,
    db,
    error::{ApiResult, AppError},
    state::AppState,
};

pub const DEFAULT_BUILD_RETENTION_DAYS: i64 = 30;
pub const DEFAULT_MAX_BUILDS_PER_PIPELINE: i64 = 100;
pub const DEFAULT_ARTIFACT_RETENTION_DAYS: i64 = 14;

#[derive(Debug, Clone, Serialize)]
pub struct RetentionPolicy {
    pub build_retention_days: i64,
    pub max_builds_per_pipeline: i64,
    pub artifact_retention_days: i64,
    pub enabled: bool,
    pub last_run_at: String,
    pub last_summary: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RetentionReport {
    pub dry_run: bool,
    pub deleted_builds: i64,
    pub deleted_runs: i64,
    pub deleted_logs: i64,
    pub deleted_artifacts: i64,
    pub deleted_alert_deliveries: i64,
    pub deleted_job_runs: i64,
    pub freed_bytes: i64,
    pub remaining_builds: i64,
    pub remaining_artifacts: i64,
    pub artifacts_dir_bytes: i64,
}

pub fn cutoff_ts(days: i64) -> String {
    let clamped = days.clamp(1, 365);
    (chrono::Utc::now() - chrono::Duration::days(clamped))
        .format("%Y-%m-%d %H:%M:%S%.3f")
        .to_string()
}

pub fn clamp_policy(build_days: i64, max_builds: i64, artifact_days: i64) -> (i64, i64, i64) {
    (
        build_days.clamp(1, 365),
        max_builds.clamp(10, 5000),
        artifact_days.clamp(1, 365),
    )
}

pub async fn load_policy(pool: &sqlx::PgPool, tenant_id: &str) -> RetentionPolicy {
    let row = sqlx::query("SELECT * FROM retention_policy WHERE tenant_id = $1")
        .bind(tenant_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();
    if let Some(r) = row {
        let (bd, mb, ad) = clamp_policy(
            db::col_i64(&r, "build_retention_days"),
            db::col_i64(&r, "max_builds_per_pipeline"),
            db::col_i64(&r, "artifact_retention_days"),
        );
        RetentionPolicy {
            build_retention_days: bd,
            max_builds_per_pipeline: mb,
            artifact_retention_days: ad,
            enabled: db::col_i64(&r, "enabled") != 0,
            last_run_at: db::col_str(&r, "last_run_at"),
            last_summary: db::col_str(&r, "last_summary"),
        }
    } else {
        RetentionPolicy {
            build_retention_days: DEFAULT_BUILD_RETENTION_DAYS,
            max_builds_per_pipeline: DEFAULT_MAX_BUILDS_PER_PIPELINE,
            artifact_retention_days: DEFAULT_ARTIFACT_RETENTION_DAYS,
            enabled: true,
            last_run_at: String::new(),
            last_summary: String::new(),
        }
    }
}

async fn collect_protected_build_ids(pool: &sqlx::PgPool, tenant_id: &str) -> HashSet<String> {
    let mut set = HashSet::new();
    // 保护运行中/排队中/待审批的构建
    if let Ok(rows) = sqlx::query(
        "SELECT id FROM build WHERE tenant_id = $1 AND status IN ('queued','running','waiting_approval')",
    )
    .bind(tenant_id)
    .fetch_all(pool)
    .await
    {
        for r in rows {
            set.insert(db::col_str(&r, "id"));
        }
    }
    // 保护每个环境最近一次成功部署的构建，防止误删回滚目标
    if let Ok(rows) = sqlx::query(
        "SELECT DISTINCT ON (environment_id) build_id
         FROM deployment
         WHERE tenant_id = $1 AND status = 'succeeded'
         ORDER BY environment_id, created_at DESC",
    )
    .bind(tenant_id)
    .fetch_all(pool)
    .await
    {
        for r in rows {
            let bid = db::col_str(&r, "build_id");
            if !bid.is_empty() {
                set.insert(bid);
            }
        }
    }
    set
}

async fn remove_artifact_file_safe(data_dir: &Path, path_str: &str) {
    if path_str.trim().is_empty() {
        return;
    }
    let Ok(canon_root) = std::fs::canonicalize(data_dir) else {
        return;
    };
    let Ok(canon_file) = std::fs::canonicalize(path_str) else {
        return;
    };
    if canon_file.starts_with(&canon_root) && canon_file.is_file() {
        let _ = tokio::fs::remove_file(&canon_file).await;
    }
}

pub async fn run_cleanup_for_tenant(
    state: &Arc<AppState>,
    tenant_id: &str,
    dry_run: bool,
) -> Result<RetentionReport, String> {
    let policy = load_policy(&state.db, tenant_id).await;
    let protected = collect_protected_build_ids(&state.db, tenant_id).await;
    let build_cutoff = cutoff_ts(policy.build_retention_days);
    let art_cutoff = cutoff_ts(policy.artifact_retention_days);

    // 1. 找出待清理构建（过期 或 超过单流水线保留上限，排除活跃及部署回滚目标）
    let candidate_builds = sqlx::query(
        "WITH ranked AS (
           SELECT id, started_at, status,
                  ROW_NUMBER() OVER (PARTITION BY pipeline_id ORDER BY started_at DESC) AS rn
           FROM build
           WHERE tenant_id = $1
         )
         SELECT id, started_at, status, rn
         FROM ranked
         WHERE status NOT IN ('queued','running','waiting_approval')
           AND (started_at < $2 OR rn > $3)",
    )
    .bind(tenant_id)
    .bind(&build_cutoff)
    .bind(policy.max_builds_per_pipeline)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;

    let mut build_ids_to_del: Vec<String> = Vec::new();
    let mut build_del_set: HashSet<String> = HashSet::new();
    for r in candidate_builds {
        let bid = db::col_str(&r, "id");
        if protected.contains(&bid) {
            continue;
        }
        if build_del_set.insert(bid.clone()) {
            build_ids_to_del.push(bid);
        }
    }

    // 2. 找出待清理制品（所属构建已过期超出 artifact_retention_days，或所属构建将被删除）
    let art_rows = sqlx::query(
        "SELECT a.id, a.build_id, a.path, a.size, b.started_at
         FROM artifact a
         LEFT JOIN build b ON b.id = a.build_id
         WHERE a.tenant_id = $1",
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;

    let mut art_ids_to_del: Vec<(String, String, i64)> = Vec::new();
    let mut freed_bytes = 0i64;
    for r in art_rows {
        let aid = db::col_str(&r, "id");
        let bid = db::col_str(&r, "build_id");
        let path = db::col_str(&r, "path");
        let size = db::col_i64(&r, "size").max(0);
        let started_at = db::col_str(&r, "started_at");
        if protected.contains(&bid) {
            continue;
        }
        let expired = !started_at.is_empty() && started_at < art_cutoff;
        if build_del_set.contains(&bid) || expired {
            freed_bytes += size;
            art_ids_to_del.push((aid, path, size));
        }
    }

    let mut deleted_logs = 0i64;
    let mut deleted_runs = 0i64;
    let mut deleted_alert_deliveries = 0i64;
    let mut deleted_job_runs = 0i64;

    if !dry_run {
        // 先删制品文件与数据库记录
        for (aid, path, _) in &art_ids_to_del {
            remove_artifact_file_safe(&state.cfg.data_dir, path).await;
            let _ = sqlx::query("DELETE FROM artifact WHERE id = $1 AND tenant_id = $2")
                .bind(aid)
                .bind(tenant_id)
                .execute(&state.db)
                .await;
        }

        // 删除构建日志、审批记录、AI 诊断和构建记录
        if !build_ids_to_del.is_empty() {
            for chunk in build_ids_to_del.chunks(200) {
                let ids: Vec<String> = chunk.to_vec();
                if let Ok(res) = sqlx::query("DELETE FROM build_log WHERE tenant_id = $1 AND build_id = ANY($2)")
                    .bind(tenant_id)
                    .bind(&ids)
                    .execute(&state.db)
                    .await
                {
                    deleted_logs += res.rows_affected() as i64;
                }
                let _ = sqlx::query("DELETE FROM approval_gate WHERE build_id = ANY($1)")
                    .bind(&ids)
                    .execute(&state.db)
                    .await;
                let _ = sqlx::query("DELETE FROM build_diagnosis WHERE tenant_id = $1 AND build_id = ANY($2)")
                    .bind(tenant_id)
                    .bind(&ids)
                    .execute(&state.db)
                    .await;
                let _ = sqlx::query("DELETE FROM build WHERE tenant_id = $1 AND id = ANY($2)")
                    .bind(tenant_id)
                    .bind(&ids)
                    .execute(&state.db)
                    .await;
            }
        }

        // 清理已无任何子构建且超过保留期的 workflow_run
        if let Ok(res) = sqlx::query(
            "DELETE FROM workflow_run wr
             WHERE wr.tenant_id = $1
               AND wr.status NOT IN ('queued','running','waiting_approval')
               AND wr.created_at < $2
               AND NOT EXISTS (SELECT 1 FROM build b WHERE b.run_id = wr.id)",
        )
        .bind(tenant_id)
        .bind(&build_cutoff)
        .execute(&state.db)
        .await
        {
            deleted_runs = res.rows_affected() as i64;
        }
        // 清理超期的告警投递记录与调度脚本运行历史
        if let Ok(res) = sqlx::query("DELETE FROM alert_delivery WHERE tenant_id = $1 AND ts < $2")
            .bind(tenant_id)
            .bind(&build_cutoff)
            .execute(&state.db)
            .await
        {
            deleted_alert_deliveries = res.rows_affected() as i64;
        }
        if let Ok(res) = sqlx::query(
            "DELETE FROM job_run WHERE tenant_id = $1 AND status NOT IN ('running','queued') AND started_at < $2",
        )
        .bind(tenant_id)
        .bind(&build_cutoff)
        .execute(&state.db)
        .await
        {
            deleted_job_runs = res.rows_affected() as i64;
        }
    } else {
        if !build_ids_to_del.is_empty() {
            for chunk in build_ids_to_del.chunks(200) {
                let ids: Vec<String> = chunk.to_vec();
                if let Ok(r) = sqlx::query("SELECT COUNT(*)::BIGINT AS cnt FROM build_log WHERE tenant_id = $1 AND build_id = ANY($2)")
                    .bind(tenant_id)
                    .bind(&ids)
                    .fetch_one(&state.db)
                    .await
                {
                    deleted_logs += db::col_i64(&r, "cnt");
                }
            }
        }
        if let Ok(r) = sqlx::query(
            "SELECT COUNT(*)::BIGINT AS cnt FROM workflow_run wr
             WHERE wr.tenant_id = $1
               AND wr.status NOT IN ('queued','running','waiting_approval')
               AND wr.created_at < $2
               AND NOT EXISTS (SELECT 1 FROM build b WHERE b.run_id = wr.id)",
        )
        .bind(tenant_id)
        .bind(&build_cutoff)
        .fetch_one(&state.db)
        .await
        {
            deleted_runs = db::col_i64(&r, "cnt");
        }
        if let Ok(r) = sqlx::query("SELECT COUNT(*)::BIGINT AS cnt FROM alert_delivery WHERE tenant_id = $1 AND ts < $2")
            .bind(tenant_id)
            .bind(&build_cutoff)
            .fetch_one(&state.db)
            .await
        {
            deleted_alert_deliveries = db::col_i64(&r, "cnt");
        }
        if let Ok(r) = sqlx::query(
            "SELECT COUNT(*)::BIGINT AS cnt FROM job_run WHERE tenant_id = $1 AND status NOT IN ('running','queued') AND started_at < $2",
        )
        .bind(tenant_id)
        .bind(&build_cutoff)
        .fetch_one(&state.db)
        .await
        {
            deleted_job_runs = db::col_i64(&r, "cnt");
        }
    }

    let remaining_builds = sqlx::query("SELECT COUNT(*)::BIGINT AS cnt FROM build WHERE tenant_id = $1")
        .bind(tenant_id)
        .fetch_one(&state.db)
        .await
        .map(|r| db::col_i64(&r, "cnt"))
        .unwrap_or(0);
    let art_stat = sqlx::query("SELECT COUNT(*)::BIGINT AS cnt, COALESCE(SUM(size), 0)::BIGINT AS bytes FROM artifact WHERE tenant_id = $1")
        .bind(tenant_id)
        .fetch_one(&state.db)
        .await;
    let (remaining_artifacts, artifacts_dir_bytes) = match art_stat {
        Ok(r) => (db::col_i64(&r, "cnt"), db::col_i64(&r, "bytes")),
        Err(_) => (0, 0),
    };

    let report = RetentionReport {
        dry_run,
        deleted_builds: build_ids_to_del.len() as i64,
        deleted_runs,
        deleted_logs,
        deleted_artifacts: art_ids_to_del.len() as i64,
        deleted_alert_deliveries,
        deleted_job_runs,
        freed_bytes,
        remaining_builds,
        remaining_artifacts,
        artifacts_dir_bytes,
    };

    if !dry_run {
        let now = db::now_ts();
        let mut summary = format!(
            "清理构建 {} 条、日志 {} 行、制品 {} 个（释放 {:.2} MiB）",
            report.deleted_builds,
            report.deleted_logs,
            report.deleted_artifacts,
            report.freed_bytes as f64 / (1024.0 * 1024.0)
        );
        if report.deleted_alert_deliveries > 0 || report.deleted_job_runs > 0 {
            summary.push_str(&format!(
                "，告警投递 {} 条、调度历史 {} 条",
                report.deleted_alert_deliveries, report.deleted_job_runs
            ));
        }
        let _ = sqlx::query(
            "INSERT INTO retention_policy (tenant_id, build_retention_days, max_builds_per_pipeline, artifact_retention_days, enabled, last_run_at, last_summary, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
             ON CONFLICT (tenant_id) DO UPDATE SET last_run_at = EXCLUDED.last_run_at, last_summary = EXCLUDED.last_summary, updated_at = EXCLUDED.updated_at",
        )
        .bind(tenant_id)
        .bind(policy.build_retention_days)
        .bind(policy.max_builds_per_pipeline)
        .bind(policy.artifact_retention_days)
        .bind(if policy.enabled { 1i64 } else { 0i64 })
        .bind(&now)
        .bind(&summary)
        .bind(&now)
        .execute(&state.db)
        .await;
        db::audit(&state.db, tenant_id, "system", "retention.cleanup", "retention_policy", tenant_id, "ok", &summary).await;
    }

    Ok(report)
}

pub async fn run_scheduled_cleanup(state: &Arc<AppState>) {
    let tenants = sqlx::query("SELECT id FROM tenant")
        .fetch_all(&state.db)
        .await
        .unwrap_or_default();
    for r in tenants {
        let tid = db::col_str(&r, "id");
        let pol = load_policy(&state.db, &tid).await;
        if !pol.enabled {
            continue;
        }
        match run_cleanup_for_tenant(state, &tid, false).await {
            Ok(rep) => {
                if rep.deleted_builds > 0 || rep.deleted_artifacts > 0 {
                    tracing::info!(
                        "retention cleanup tenant={tid}: builds={} artifacts={} freed={}B",
                        rep.deleted_builds, rep.deleted_artifacts, rep.freed_bytes
                    );
                }
            }
            Err(e) => tracing::warn!("retention cleanup tenant={tid} failed: {e}"),
        }
    }
}

pub async fn get_policy(State(s): State<Arc<AppState>>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require("viewer")?;
    let policy = load_policy(&s.db, &auth.tenant_id).await;
    let total_builds = sqlx::query("SELECT COUNT(*)::BIGINT AS cnt FROM build WHERE tenant_id = $1")
        .bind(&auth.tenant_id)
        .fetch_one(&s.db)
        .await
        .map(|r| db::col_i64(&r, "cnt"))
        .unwrap_or(0);
    let art_stat = sqlx::query("SELECT COUNT(*)::BIGINT AS cnt, COALESCE(SUM(size), 0)::BIGINT AS bytes FROM artifact WHERE tenant_id = $1")
        .bind(&auth.tenant_id)
        .fetch_one(&s.db)
        .await;
    let (total_artifacts, artifacts_bytes) = match art_stat {
        Ok(r) => (db::col_i64(&r, "cnt"), db::col_i64(&r, "bytes")),
        Err(_) => (0, 0),
    };
    Ok(Json(json!({
        "policy": policy,
        "stats": {
            "total_builds": total_builds,
            "total_artifacts": total_artifacts,
            "artifacts_bytes": artifacts_bytes,
        },
        "is_admin": auth.role == "admin",
    })))
}

#[derive(Deserialize)]
pub struct UpdateRetentionReq {
    pub build_retention_days: i64,
    pub max_builds_per_pipeline: i64,
    pub artifact_retention_days: i64,
    pub enabled: Option<bool>,
}

pub async fn update_policy(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    Json(req): Json<UpdateRetentionReq>,
) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let (bd, mb, ad) = clamp_policy(
        req.build_retention_days,
        req.max_builds_per_pipeline,
        req.artifact_retention_days,
    );
    let enabled = req.enabled.unwrap_or(true);
    let now = db::now_ts();
    sqlx::query(
        "INSERT INTO retention_policy (tenant_id, build_retention_days, max_builds_per_pipeline, artifact_retention_days, enabled, last_run_at, last_summary, updated_at)
         VALUES ($1,$2,$3,$4,$5,'','',$6)
         ON CONFLICT (tenant_id) DO UPDATE SET
           build_retention_days = EXCLUDED.build_retention_days,
           max_builds_per_pipeline = EXCLUDED.max_builds_per_pipeline,
           artifact_retention_days = EXCLUDED.artifact_retention_days,
           enabled = EXCLUDED.enabled,
           updated_at = EXCLUDED.updated_at",
    )
    .bind(&auth.tenant_id)
    .bind(bd)
    .bind(mb)
    .bind(ad)
    .bind(if enabled { 1i64 } else { 0i64 })
    .bind(&now)
    .execute(&s.db)
    .await?;
    db::audit(
        &s.db,
        &auth.tenant_id,
        &auth.actor(),
        "retention.policy",
        "retention_policy",
        &auth.tenant_id,
        "ok",
        &format!("build_days={bd}, max_builds={mb}, artifact_days={ad}, enabled={enabled}"),
    )
    .await;
    get_policy(State(s), auth).await
}

#[derive(Deserialize, Default)]
pub struct RunCleanupReq {
    pub dry_run: Option<bool>,
}

pub async fn run_cleanup_now(
    State(s): State<Arc<AppState>>,
    auth: Auth,
    body: Option<Json<RunCleanupReq>>,
) -> ApiResult<Json<Value>> {
    auth.require("admin")?;
    let dry_run = body.and_then(|b| b.dry_run).unwrap_or(false);
    let report = run_cleanup_for_tenant(&s, &auth.tenant_id, dry_run)
        .await
        .map_err(AppError::internal)?;
    Ok(Json(json!(report)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_and_cutoff_behave_safely() {
        assert_eq!(clamp_policy(0, 5, 999), (1, 10, 365));
        assert_eq!(clamp_policy(30, 100, 14), (30, 100, 14));
        let ts = cutoff_ts(7);
        assert!(ts < db::now_ts());
        assert_eq!(ts.len(), 23);
    }
}
