use kunai_agent_proto::AgentMetrics;
use std::path::Path;

pub fn collect_host_metrics(disk_path: &Path) -> AgentMetrics {
    let mut m = collect_platform(disk_path);
    m.cpu_percent = m.cpu_percent.clamp(0.0, 100.0);
    m.sampled_at = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string();
    m
}

#[cfg(unix)]
fn disk_usage_statvfs(path: &Path) -> (u64, u64) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let target = if path.exists() { path } else { Path::new("/") };
    let Ok(cpath) = CString::new(target.as_os_str().as_bytes()) else {
        return (0, 0);
    };
    unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(cpath.as_ptr(), &mut st) != 0 {
            return (0, 0);
        }
        let frsize = if st.f_frsize > 0 { st.f_frsize as u64 } else { st.f_bsize as u64 };
        let total = (st.f_blocks as u64).saturating_mul(frsize);
        let avail = (st.f_bavail as u64).saturating_mul(frsize);
        let used = total.saturating_sub(avail);
        (used, total)
    }
}

#[cfg(target_os = "linux")]
fn collect_platform(disk_path: &Path) -> AgentMetrics {
    use std::sync::{LazyLock, Mutex};
    static PREV_CPU: LazyLock<Mutex<Option<(u64, u64)>>> = LazyLock::new(|| Mutex::new(None));

    let mut m = AgentMetrics::default();
    if let Ok(stat) = std::fs::read_to_string("/proc/stat") {
        if let Some(first) = stat.lines().next() {
            let parts: Vec<u64> = first
                .split_whitespace()
                .skip(1)
                .filter_map(|s| s.parse::<u64>().ok())
                .collect();
            if parts.len() >= 4 {
                let total: u64 = parts.iter().sum();
                let idle = parts[3].saturating_add(parts.get(4).copied().unwrap_or(0));
                let mut prev = PREV_CPU.lock().unwrap();
                if let Some((pt, pi)) = *prev {
                    let dt = total.saturating_sub(pt);
                    let di = idle.saturating_sub(pi);
                    if dt > 0 {
                        m.cpu_percent = ((dt.saturating_sub(di)) as f64 / dt as f64 * 100.0) as f32;
                    }
                }
                *prev = Some((total, idle));
            }
        }
    }

    if let Ok(mem) = std::fs::read_to_string("/proc/meminfo") {
        let mut total_kb = 0u64;
        let mut avail_kb = 0u64;
        let mut free_kb = 0u64;
        for line in mem.lines() {
            let mut it = line.split_whitespace();
            let key = it.next().unwrap_or("");
            let val = it.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            match key {
                "MemTotal:" => total_kb = val,
                "MemAvailable:" => avail_kb = val,
                "MemFree:" => free_kb = val,
                _ => {}
            }
        }
        let eff_avail = if avail_kb > 0 { avail_kb } else { free_kb };
        m.mem_total_bytes = total_kb.saturating_mul(1024);
        m.mem_used_bytes = total_kb.saturating_sub(eff_avail).saturating_mul(1024);
    }

    if let Ok(load) = std::fs::read_to_string("/proc/loadavg") {
        m.load_avg_1m = load
            .split_whitespace()
            .next()
            .and_then(|s| s.parse::<f32>().ok())
            .unwrap_or(0.0);
    }

    if let Ok(up) = std::fs::read_to_string("/proc/uptime") {
        m.uptime_secs = up
            .split_whitespace()
            .next()
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0) as u64;
    }

    let (disk_used, disk_total) = disk_usage_statvfs(disk_path);
    m.disk_used_bytes = disk_used;
    m.disk_total_bytes = disk_total;
    m
}

#[cfg(target_os = "macos")]
fn collect_platform(disk_path: &Path) -> AgentMetrics {
    use std::process::Command;

    let mut m = AgentMetrics::default();
    unsafe {
        let mut loads = [0.0f64; 1];
        if libc::getloadavg(loads.as_mut_ptr(), 1) == 1 {
            m.load_avg_1m = loads[0] as f32;
        }
    }

    let (disk_used, disk_total) = disk_usage_statvfs(disk_path);
    m.disk_used_bytes = disk_used;
    m.disk_total_bytes = disk_total;

    if let Ok(out) = Command::new("sysctl").args(["-n", "hw.memsize"]).output() {
        if let Ok(s) = String::from_utf8(out.stdout) {
            m.mem_total_bytes = s.trim().parse::<u64>().unwrap_or(0);
        }
    }

    if let Ok(out) = Command::new("vm_stat").output() {
        let txt = String::from_utf8_lossy(&out.stdout);
        let mut page_size = 4096u64;
        let mut active = 0u64;
        let mut wired = 0u64;
        let mut compressed = 0u64;
        for line in txt.lines() {
            if let Some(pos) = line.find("page size of ") {
                let tail = &line[pos + "page size of ".len()..];
                if let Some(ps) = tail.split_whitespace().next().and_then(|s| s.parse::<u64>().ok()) {
                    page_size = ps;
                }
            } else if let Some((k, v)) = line.split_once(':') {
                let val = v.trim().trim_end_matches('.').parse::<u64>().unwrap_or(0);
                match k.trim() {
                    "Pages active" => active = val,
                    "Pages wired down" => wired = val,
                    "Pages occupied by compressor" => compressed = val,
                    _ => {}
                }
            }
        }
        let used = active.saturating_add(wired).saturating_add(compressed).saturating_mul(page_size);
        m.mem_used_bytes = if m.mem_total_bytes > 0 { used.min(m.mem_total_bytes) } else { used };
    }

    let cpus = std::thread::available_parallelism().map(|n| n.get() as f32).unwrap_or(1.0).max(1.0);
    if let Ok(out) = Command::new("ps").args(["-A", "-o", "%cpu"]).output() {
        let txt = String::from_utf8_lossy(&out.stdout);
        let sum: f32 = txt
            .lines()
            .skip(1)
            .filter_map(|l| l.trim().parse::<f32>().ok())
            .sum();
        m.cpu_percent = (sum / cpus).clamp(0.0, 100.0);
    }

    if let Ok(out) = Command::new("sysctl").args(["-n", "kern.boottime"]).output() {
        let txt = String::from_utf8_lossy(&out.stdout);
        if let Some(pos) = txt.find("sec = ") {
            let tail = &txt[pos + "sec = ".len()..];
            if let Some(sec) = tail.split([',', ' ', '}']).next().and_then(|s| s.parse::<i64>().ok()) {
                let now = chrono::Utc::now().timestamp();
                if now > sec {
                    m.uptime_secs = (now - sec) as u64;
                }
            }
        }
    }
    m
}

#[cfg(target_os = "windows")]
fn collect_platform(disk_path: &Path) -> AgentMetrics {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows_sys::Win32::System::SystemInformation::{
        GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX,
    };

    let mut m = AgentMetrics::default();
    unsafe {
        let mut ms: MEMORYSTATUSEX = std::mem::zeroed();
        ms.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut ms) != 0 {
            m.mem_total_bytes = ms.ullTotalPhys;
            m.mem_used_bytes = ms.ullTotalPhys.saturating_sub(ms.ullAvailPhys);
        }
        m.uptime_secs = GetTickCount64() / 1000;

        let target = if disk_path.exists() { disk_path } else { Path::new("C:\\") };
        let wide: Vec<u16> = target.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut avail = 0u64;
        let mut total = 0u64;
        let mut free = 0u64;
        if GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) != 0 {
            m.disk_total_bytes = total;
            m.disk_used_bytes = total.saturating_sub(avail);
        }
    }
    m
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn collect_platform(_disk_path: &Path) -> AgentMetrics {
    AgentMetrics::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_metrics_reports_memory_disk_and_cpu_bounds() {
        let m = collect_host_metrics(Path::new("."));
        assert!(m.mem_total_bytes > 0, "expected non-zero memory total");
        assert!(m.disk_total_bytes > 0, "expected non-zero disk total");
        assert!(m.cpu_percent >= 0.0 && m.cpu_percent <= 100.0);
        assert!(!m.sampled_at.is_empty());
    }
}
