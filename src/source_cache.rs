use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::Mutex;

#[derive(Debug, Clone)]
pub struct PreparedSource {
    pub src_dir: PathBuf,
    pub commit_sha: String,
    pub short_sha: String,
    pub branch: String,
    pub is_git: bool,
}

struct RunSourceSlot {
    source: Option<PreparedSource>,
    tar_path: Option<PathBuf>,
    tar_size: u64,
}

pub struct RunSourceCache {
    slots: Mutex<HashMap<String, Arc<Mutex<RunSourceSlot>>>>,
}

impl RunSourceCache {
    pub fn new() -> Self {
        Self {
            slots: Mutex::new(HashMap::new()),
        }
    }

    async fn slot(&self, key: &str) -> Arc<Mutex<RunSourceSlot>> {
        let mut g = self.slots.lock().await;
        g.entry(key.to_string())
            .or_insert_with(|| {
                Arc::new(Mutex::new(RunSourceSlot {
                    source: None,
                    tar_path: None,
                    tar_size: 0,
                }))
            })
            .clone()
    }

    /// Singleflight source preparation per Run (or standalone build).
    /// Returns `(PreparedSource, reused)`.
    pub async fn ensure_source<W, WFut, F, FFut>(
        &self,
        key: &str,
        on_wait: W,
        fetch: F,
    ) -> Result<(PreparedSource, bool), String>
    where
        W: FnOnce() -> WFut,
        WFut: std::future::Future<Output = ()>,
        F: FnOnce() -> FFut,
        FFut: std::future::Future<Output = Result<PreparedSource, String>>,
    {
        let slot = self.slot(key).await;
        let mut guard = match slot.try_lock() {
            Ok(g) => g,
            Err(_) => {
                on_wait().await;
                slot.lock().await
            }
        };
        if let Some(src) = &guard.source {
            return Ok((src.clone(), true));
        }
        let src = fetch().await?;
        guard.source = Some(src.clone());
        Ok((src, false))
    }

    /// Lazily pack `source.tar.gz` once per Run and reuse it across all agent/ssh jobs.
    /// Returns `(tar_path, size_bytes, reused)`.
    pub async fn ensure_tarball(
        &self,
        key: &str,
        tar_dest: PathBuf,
    ) -> Result<(PathBuf, u64, bool), String> {
        let slot = self.slot(key).await;
        let mut guard = slot.lock().await;
        if let Some(p) = &guard.tar_path {
            if p.is_file() {
                return Ok((p.clone(), guard.tar_size, true));
            }
        }
        let src_dir = guard
            .source
            .as_ref()
            .ok_or_else(|| "源码尚未准备".to_string())?
            .src_dir
            .clone();
        let dst_clone = tar_dest.clone();
        tokio::task::spawn_blocking(move || crate::agent::pack_dir_tar_gz(&src_dir, &dst_clone))
            .await
            .map_err(|e| format!("打包线程失败: {e}"))??;
        let size = tokio::fs::metadata(&tar_dest)
            .await
            .map(|m| m.len())
            .unwrap_or(0);
        guard.tar_path = Some(tar_dest.clone());
        guard.tar_size = size;
        Ok((tar_dest, size, false))
    }

    pub async fn cleanup(&self, key: &str, data_dir: &Path) {
        self.slots.lock().await.remove(key);
        let dir = run_source_root(data_dir, key);
        if dir.exists() {
            if let Err(e) = tokio::fs::remove_dir_all(&dir).await {
                tracing::warn!("cleanup run source cache failed ({}): {e}", dir.display());
            }
        }
    }
}

pub fn run_source_root(data_dir: &Path, key: &str) -> PathBuf {
    data_dir.join("tmp-run-sources").join(key)
}

pub async fn cleanup_orphaned(data_dir: &Path, active_run_ids: &HashSet<String>) {
    let root = data_dir.join("tmp-run-sources");
    let Ok(mut rd) = tokio::fs::read_dir(&root).await else {
        return;
    };
    while let Ok(Some(entry)) = rd.next_entry().await {
        let name = entry.file_name().to_string_lossy().to_string();
        if !active_run_ids.contains(&name) {
            let path = entry.path();
            let res = if path.is_dir() {
                tokio::fs::remove_dir_all(&path).await
            } else {
                tokio::fs::remove_file(&path).await
            };
            if let Err(e) = res {
                tracing::warn!("cleanup orphaned run source failed ({}): {e}", path.display());
            }
        }
    }
}

pub fn copy_dir_all(src: &Path, dst: &Path, exclude_build_dirs: bool) -> Result<(), String> {
    std::fs::create_dir_all(dst)
        .map_err(|e| format!("创建目标工作区失败 {}: {e}", dst.display()))?;
    copy_dir_walk(src, dst, exclude_build_dirs)
}

fn copy_dir_walk(src: &Path, dst: &Path, exclude_build_dirs: bool) -> Result<(), String> {
    let entries = std::fs::read_dir(src)
        .map_err(|e| format!("读取源目录失败 {}: {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().to_string();
        if exclude_build_dirs && matches!(name.as_str(), "target" | "node_modules") {
            continue;
        }
        let from = entry.path();
        let meta = std::fs::symlink_metadata(&from).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let to = dst.join(&name);
        if meta.is_dir() {
            std::fs::create_dir_all(&to)
                .map_err(|e| format!("创建目录失败 {}: {e}", to.display()))?;
            copy_dir_walk(&from, &to, exclude_build_dirs)?;
        } else if meta.is_file() {
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("创建父目录失败 {}: {e}", parent.display()))?;
            }
            std::fs::copy(&from, &to)
                .map_err(|e| format!("复制文件失败 {} -> {}: {e}", from.display(), to.display()))?;
        }
    }
    Ok(())
}

pub async fn read_git_head(dir: &Path) -> (String, String) {
    let dir_s = dir.display().to_string();
    let full = match tokio::process::Command::new("git")
        .args(["-C", &dir_s, "rev-parse", "HEAD"])
        .output()
        .await
    {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        _ => return (String::new(), String::new()),
    };
    let short = match tokio::process::Command::new("git")
        .args(["-C", &dir_s, "rev-parse", "--short", "HEAD"])
        .output()
        .await
    {
        Ok(o) if o.status.success() => {
            let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if s.is_empty() { full.chars().take(8).collect() } else { s }
        }
        _ => full.chars().take(8).collect(),
    };
    (full, short)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn singleflight_reuses_source_and_tarball() {
        let tmp = std::env::temp_dir().join(format!("kf-sc-sf-{}", crate::db::new_id()));
        let src_dir = tmp.join("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(src_dir.join("hello.txt"), "world").unwrap();

        let cache = Arc::new(RunSourceCache::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let waits = Arc::new(AtomicUsize::new(0));

        let mut handles = Vec::new();
        for _ in 0..4 {
            let c = cache.clone();
            let calls_c = calls.clone();
            let waits_c = waits.clone();
            let sd = src_dir.clone();
            handles.push(tokio::spawn(async move {
                c.ensure_source(
                    "run-1",
                    || async {
                        waits_c.fetch_add(1, Ordering::SeqCst);
                    },
                    || async {
                        calls_c.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                        Ok(PreparedSource {
                            src_dir: sd,
                            commit_sha: "abcdef123456".into(),
                            short_sha: "abcdef1".into(),
                            branch: "main".into(),
                            is_git: true,
                        })
                    },
                )
                .await
                .unwrap()
            }));
        }

        let mut reused_count = 0;
        for h in handles {
            let (src, reused) = h.await.unwrap();
            assert_eq!(src.commit_sha, "abcdef123456");
            if reused {
                reused_count += 1;
            }
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(reused_count, 3);
        assert!(waits.load(Ordering::SeqCst) >= 1);

        let tar_dest = run_source_root(&tmp, "run-1").join("source.tar.gz");
        let (p1, sz1, r1) = cache.ensure_tarball("run-1", tar_dest.clone()).await.unwrap();
        let (p2, sz2, r2) = cache.ensure_tarball("run-1", tar_dest).await.unwrap();
        assert!(!r1);
        assert!(r2);
        assert_eq!(p1, p2);
        assert!(sz1 > 0);
        assert_eq!(sz1, sz2);

        cache.cleanup("run-1", &tmp).await;
        assert!(!run_source_root(&tmp, "run-1").exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn copy_dir_all_respects_exclude() {
        let base = std::env::temp_dir().join(format!("kf-sc-cp-{}", crate::db::new_id()));
        let src = base.join("src");
        let dst_excl = base.join("dst_excl");
        let dst_all = base.join("dst_all");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::create_dir_all(src.join("target/debug")).unwrap();
        std::fs::create_dir_all(src.join("node_modules/pkg")).unwrap();
        std::fs::write(src.join("a.txt"), "a").unwrap();
        std::fs::write(src.join("sub/b.txt"), "b").unwrap();
        std::fs::write(src.join("target/debug/bin"), "x").unwrap();
        std::fs::write(src.join("node_modules/pkg/i.js"), "y").unwrap();

        copy_dir_all(&src, &dst_excl, true).unwrap();
        assert!(dst_excl.join("a.txt").exists());
        assert!(dst_excl.join("sub/b.txt").exists());
        assert!(!dst_excl.join("target").exists());
        assert!(!dst_excl.join("node_modules").exists());

        copy_dir_all(&src, &dst_all, false).unwrap();
        assert!(dst_all.join("target/debug/bin").exists());
        assert!(dst_all.join("node_modules/pkg/i.js").exists());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn cleanup_orphaned_removes_only_inactive_runs() {
        let base = std::env::temp_dir().join(format!("kf-sc-orphan-{}", crate::db::new_id()));
        let active_dir = run_source_root(&base, "run-active");
        let stale_dir = run_source_root(&base, "run-stale");
        std::fs::create_dir_all(&active_dir).unwrap();
        std::fs::create_dir_all(&stale_dir).unwrap();
        std::fs::write(active_dir.join("keep.txt"), "ok").unwrap();
        std::fs::write(stale_dir.join("drop.txt"), "bye").unwrap();

        let mut active = HashSet::new();
        active.insert("run-active".to_string());
        cleanup_orphaned(&base, &active).await;

        assert!(active_dir.exists());
        assert!(active_dir.join("keep.txt").exists());
        assert!(!stale_dir.exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
