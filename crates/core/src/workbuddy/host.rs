//! WorkBuddy 宿主存活探测:扫 `~/.workbuddy/sessions/` 注册表,返回存活宿主中最早的进程启动时刻。
//!
//! 注册表由 WorkBuddy 的 CLI 宿主进程维护:启动即写 `sessions/<pid>.json`,正常退出即删
//! (被强杀时残留)。只认文件名为 `<pid>.json` 的条目 —— `manual-*.json` 是手工登记项、
//! `*.tmp` 是写一半的残留,都不算宿主。

use serde::Deserialize;
use std::path::Path;

/// 注册文件实测结构(节选)。只用于校验「这个活着的 pid 还是不是当初登记的宿主」。
#[derive(Deserialize)]
struct RegistryEntry {
    /// CLI 宿主登记时刻(epoch 毫秒;老版本可能写秒)。
    #[serde(rename = "startedAt", default)]
    started_at: Option<u64>,
}

/// 存活宿主中最早的进程启动时刻(epoch 毫秒);没有存活宿主 → None。
///
/// 启动时刻取内核的 `sys::proc_start_ms` 而非注册文件自报的值:pid 会被系统回收复用,同 pid
/// 的无关进程启动得更晚,于是先于它写入的在途行自然被上层判成残留,不会被残留的注册文件
/// 冒充成「还在跑」。拿不到内核启动时刻时(非 macOS)退回只看 pid 存活、启动时刻按未知(0)
/// 处理 —— 上层据此关闭「早于宿主启动即残留」的判定。
pub(super) fn started_at(dir: &Path) -> Option<u64> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let pid = pid_of(&e.file_name())?;
            match crate::sys::proc_start_ms(pid) {
                // 内核启动时刻既证明进程存在,也证明身份:pid 被复用后,新进程的启动必然晚于
                // 旧登记的 startedAt,这条注册文件就不再算宿主(否则旧残留会被误认成在跑)。
                Some(t) if matches_registration(&e.path(), t) => Some(t),
                Some(_) => None,
                None if crate::sys::pid_alive(pid) => Some(0),
                None => None,
            }
        })
        .min()
}

/// 注册文件的登记时刻是否与当前进程匹配。内核启动时刻必须不晚于登记时刻(留 60s 容差);
/// 字段缺失 / JSON 损坏 → 放行,避免 WorkBuddy 改字段结构后监控静默失效。
fn matches_registration(path: &Path, proc_start_ms: u64) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return true;
    };
    let Ok(entry) = serde_json::from_str::<RegistryEntry>(&text) else {
        return true;
    };
    let Some(started) = entry.started_at else {
        return true;
    };
    // 老版本可能写秒级(< 1e11),换算到毫秒再比。
    let started_ms = if started < 100_000_000_000 {
        started * 1000
    } else {
        started
    };
    proc_start_ms <= started_ms.saturating_add(60_000)
}

/// `<pid>.json` → pid;其余文件名(None)。只认 ASCII 数字,`+1` / 全角数字这类不算。
fn pid_of(name: &std::ffi::OsStr) -> Option<u32> {
    let stem = name.to_str()?.strip_suffix(".json")?;
    if stem.is_empty() || !stem.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    stem.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::{pid_of, started_at};
    use std::ffi::OsStr;
    use std::path::PathBuf;

    fn tmp_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "asig_wb_host_{tag}_{}_{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn pid_of_accepts_only_bare_pid_files() {
        assert_eq!(pid_of(OsStr::new("6086.json")), Some(6086));
        assert_eq!(pid_of(OsStr::new("0.json")), Some(0));
        // 手工登记项 / 写一半的残留 / 非数字 → 不是宿主
        assert_eq!(pid_of(OsStr::new("manual-ab12.json")), None);
        assert_eq!(pid_of(OsStr::new("43166.json.ab8e.tmp")), None);
        assert_eq!(pid_of(OsStr::new("+1.json")), None);
        assert_eq!(pid_of(OsStr::new("１２.json")), None);
        assert_eq!(pid_of(OsStr::new(".json")), None);
    }

    #[test]
    fn started_at_reports_earliest_live_host() {
        // 本进程登记成一个宿主(真实字段:pid + startedAt)→ 取到它的启动时刻,且不晚于现在。
        let dir = tmp_dir("self");
        let registration = format!(
            "{{\"pid\":{},\"startedAt\":{}}}",
            std::process::id(),
            crate::sys::now_ms()
        );
        std::fs::write(
            dir.join(format!("{}.json", std::process::id())),
            registration,
        )
        .unwrap();
        let got = started_at(&dir).expect("本进程存活,应判有宿主");
        assert!(got <= crate::sys::now_ms(), "启动时刻不应晚于当前时间");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn started_at_rejects_registration_from_previous_pid_owner() {
        // pid 复用:活着的本进程拿着旧宿主登记的 pid,但旧 startedAt 早于本进程启动 → 不算宿主。
        let dir = tmp_dir("reused");
        let old_ms = crate::sys::proc_start_ms(std::process::id()).unwrap() - 3_600_000;
        let registration = format!("{{\"pid\":{},\"startedAt\":{old_ms}}}", std::process::id());
        std::fs::write(
            dir.join(format!("{}.json", std::process::id())),
            registration,
        )
        .unwrap();
        assert_eq!(started_at(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn started_at_ignores_dead_pids_and_foreign_files() {
        // 只有死 pid / 手工项 / 残留 tmp / 损坏文件 → 无宿主(不 panic)。i32::MAX 远超 pid 上限,
        // 必是死 pid(别用 1:那是 launchd,活着)。损坏的注册内容也不影响判定。
        let dir = tmp_dir("dead");
        std::fs::write(dir.join(format!("{}.json", i32::MAX as u32)), "{}").unwrap();
        std::fs::write(dir.join(format!("{}.json", u32::MAX)), "{ not json").unwrap();
        std::fs::write(dir.join("manual-ab12.json"), "{}").unwrap();
        std::fs::write(dir.join("43166.json.ab8e.tmp"), "{}").unwrap();
        assert_eq!(started_at(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn started_at_missing_dir_is_none() {
        let dir = tmp_dir("missing");
        std::fs::remove_dir(&dir).unwrap();
        assert_eq!(started_at(&dir), None);
    }
}
