//! 跨 source 共享的系统工具:进程探测、当前时间、只读 sqlite 打开。
//! 抽离自 claude.rs / hermes/gateway.rs(pid_alive)与 openclaw/mod.rs / hermes/mod.rs
//! (now_ms / 只读 sqlite)的重复实现 —— 单一事实源。

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};

/// `kill(pid, 0) == 0` → 进程存活。ESRCH(不存在)返回非 0;pid 非法兜底 false。
/// pid 0 是「调用方进程组」而非具体进程,`kill(0,0)` 恒 0 —— 必须排除,否则网关
/// 状态文件缺 pid 字段读成 0 时恒判活。
/// SAFETY: signal 0 不发信号,只探测进程存在性;pid 来自本地状态文件,非敌对输入。
pub(crate) fn pid_alive(pid: u32) -> bool {
    let pid = i32::try_from(pid).unwrap_or(-1);
    pid > 0 && unsafe { libc::kill(pid, 0) == 0 }
}

/// 进程的内核启动时刻(epoch 毫秒);进程不存在 / 取不到 → None。
///
/// pid 会被系统回收复用(繁忙机器一天即可绕回一圈),单看 `pid_alive` 会被同 pid 的无关
/// 进程冒充。启动时刻是进程身份的一部分:先于它发生的记录不可能出自当前这个进程。
/// 仅 macOS 实现(`proc_pidinfo(PROC_PIDTBSDINFO)`);其余平台恒 None,调用方自行降级。
#[cfg(target_os = "macos")]
pub(crate) fn proc_start_ms(pid: u32) -> Option<u64> {
    let pid = i32::try_from(pid).ok().filter(|p| *p > 0)?;
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    // SAFETY: 传入按值可写的整块 `proc_bsdinfo` 缓冲与它的真实大小,flavor/arg 为文档
    // 规定的常量;返回值 = 实际写入字节数,不足一个结构体即视为该 pid 不存在。
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            &mut info as *mut libc::proc_bsdinfo as *mut libc::c_void,
            std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int,
        )
    };
    (n as usize == std::mem::size_of::<libc::proc_bsdinfo>())
        .then(|| info.pbi_start_tvsec * 1000 + info.pbi_start_tvusec / 1000)
}

/// 非 macOS 平台暂不提供进程启动时刻(语义见 macOS 版本的文档)。
#[cfg(not(target_os = "macos"))]
pub(crate) fn proc_start_ms(_pid: u32) -> Option<u64> {
    None
}

/// 当前 epoch 毫秒(时钟倒跳兜底为 0)。
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 只读打开 sqlite(`READ_ONLY | NO_MUTEX`,WAL 友好)。失败 → None。
pub(crate) fn open_readonly(path: &Path) -> Option<Connection> {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::pid_alive;

    #[test]
    fn pid_zero_is_not_alive() {
        // pid 0 = 调用方进程组,kill(0,0) 恒成功 —— 曾被误当「进程 0 存活」。
        assert!(!pid_alive(0));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn proc_start_matches_process_lifetime() {
        // 本进程的内核启动时刻:不晚于当前时间(不可能「将来才启动」),且是合理的 epoch 毫秒值
        // (非秒级、非零)—— 结构体字段错位 / 单位错会在这一步暴露。
        use super::{now_ms, proc_start_ms};
        let started = proc_start_ms(std::process::id()).expect("本进程应能取到启动时刻");
        let now = now_ms();
        assert!(started <= now, "启动时刻 {started} 晚于当前 {now}");
        assert!(started > now.saturating_sub(365 * 24 * 3600 * 1000));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn proc_start_unknown_pid_is_none() {
        // pid 0 / 超出 pid_t / 极大不存在的 pid → None(不 panic、不误报)。
        use super::proc_start_ms;
        assert!(proc_start_ms(0).is_none());
        assert!(proc_start_ms(u32::MAX).is_none());
        assert!(proc_start_ms(i32::MAX as u32).is_none());
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn proc_start_unavailable_off_macos() {
        // 非 macOS 恒 None:调用方据此降级(不把「取不到」当成 0 或当前时间)。
        assert!(super::proc_start_ms(std::process::id()).is_none());
    }
}
