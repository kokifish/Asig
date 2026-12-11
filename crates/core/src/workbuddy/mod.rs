//! WorkBuddy 状态出口:只读 `~/.workbuddy/workbuddy.db`(sqlite, WAL, WorkBuddy daemon 持续写)。
//! 和 Hermes / Zcode 同类 AgentSource:纯轮询聚合显示,不依赖 hooks。
//!
//! 数据源:
//! 1. **workbuddy.db `sessions`** —— 每个 WorkBuddy 会话一行,`status` 是 WorkBuddy 自己的任务
//!    状态机在每次迁移时落盘的值(非 UI 推断):
//!    - `working` / `planning` → Working;
//!    - `pending`(等用户输入 / 授权 / 回答提问;具体类型不落盘)→ NeedsDeci;
//!    - `failed` / `error` → Error;
//!    - 其余(`completed` / `active` / `terminated` / 未知)→ Done;`archived` 不显示。
//! 2. **宿主存活** —— `sessions/<pid>.json` 注册表里的 CLI 宿主进程须活着;不活 → 整 source 空
//!    `discover`(Asig 该 kind 自然 Offline,与 Hermes / OpenClaw 一致)。
//!
//! 时间窗口(与 zcode「最后更新 30min 内才显示」的两处差异,2026-12-10 实测):
//!   - **进行中(`working` / `planning` / `pending`)不设窗口**:WorkBuddy 只在状态迁移时写
//!     `updated_at`,长任务连跑 55min 该列纹丝不动,按窗口滤会把在跑的任务误判成完成;
//!     `pending` 更可能一等几小时。
//!   - **进行中只可能出自当前宿主**:WorkBuddy 重启时只在内存里把遗留行降级、不改写 DB,
//!     故最后活动早于宿主启动的进行中行是崩溃 / 强退的残留 → 按 Done。
//!   - 其余状态(完成 / 出错 / 空闲)按「最后更新 30min 内」窗口显示(滤历史会话)。
//!
//! 同 cwd 多会话聚合为一行(组内取最活跃状态),学 zcode / hermes 的 cwd group。label = 项目名
//! (cwd basename);cwd 是 WorkBuddy 自动生成的时间戳占位目录(无项目会话)时改用会话标题。
//! DB 不存消息正文,start / done 事件的内容取会话标题(自定义标题优先,其次自动题名)。

mod db;
mod host;

#[cfg(test)]
mod tests;

use crate::source::{AgentKind, AgentSession, AgentSource};
use crate::status::AgentStatus;
use std::collections::HashMap;
use std::path::PathBuf;

/// 会话显示窗口:非进行中的会话,最后更新在此内才显示(滤历史会话;与 zcode / hermes 同款)。
const ACTIVE_WINDOW_MS: u64 = 30 * 60 * 1000; // 30 min

/// DB 进行中状态(原始字符串 → 未判真的观测态)。SQL 预过滤与本模块判定共用这一份。
pub(super) const IN_PROGRESS: [(&str, AgentStatus); 3] = [
    ("planning", AgentStatus::Working),
    ("working", AgentStatus::Working),
    ("pending", AgentStatus::NeedsDeci),
];

pub struct WorkbuddySource {
    root: PathBuf,
    db_path: PathBuf,
}

impl WorkbuddySource {
    /// 生产构造:`~/.workbuddy/workbuddy.db` 不存在 → None(没装 WorkBuddy)。
    /// `ASIG_WORKBUDDY_ROOT`(dev):指向测试用 `.workbuddy` 根目录(`<root>/workbuddy.db` +
    /// `<root>/sessions/`);生产不设 → 默认 `~/.workbuddy`。
    pub fn new() -> Option<Self> {
        let root = match std::env::var_os("ASIG_WORKBUDDY_ROOT") {
            Some(r) => PathBuf::from(r),
            None => dirs::home_dir()?.join(".workbuddy"),
        };
        let db_path = root.join("workbuddy.db");
        if !db_path.is_file() {
            return None;
        }
        Some(Self { root, db_path })
    }

    /// 存活宿主中最早的进程启动时刻(ms);WorkBuddy 没在运行 → None。
    pub fn host_started_at(&self) -> Option<u64> {
        host::started_at(&self.root.join("sessions"))
    }

    /// (now ms, 宿主启动时刻 ms, 判定输入行)。宿主不活 / db 打不开 / 查询失败 → None。
    fn scan(&self) -> Option<(u64, u64, Vec<db::SessionRow>)> {
        let host_started = self.host_started_at()?;
        let Some(conn) = crate::sys::open_readonly(&self.db_path) else {
            log::warn!("workbuddy db 打不开: {}", self.db_path.display());
            return None;
        };
        let now = crate::sys::now_ms();
        if now == 0 {
            return None; // 时钟未就绪,早返回防历史垃圾
        }
        match db::recent_sessions(&conn, now.saturating_sub(ACTIVE_WINDOW_MS)) {
            Ok(rows) => Some((now, host_started, rows)),
            Err(e) => {
                log::warn!("workbuddy 查询失败: {e}");
                None
            }
        }
    }
}

impl AgentSource for WorkbuddySource {
    fn kind(&self) -> AgentKind {
        AgentKind::WorkBuddy
    }

    fn discover(&self) -> Vec<AgentSession> {
        let Some((now, host_started_ms, rows)) = self.scan() else {
            return Vec::new();
        };
        build_sessions(rows, now, host_started_ms)
    }
}

/// 判定 + 归并(纯函数,便于单测):每行先定观测态、滤窗口,再按 cwd 聚合。
///
/// 按 cwd 分组(同路径多会话聚合为一行,学 zcode cwd group)。cwd 缺失的会话各成一组(key 用
/// session_id,不合并)。每组取最后写入最新者为代表(label / cwd / 内容用它),状态取组内
/// 最活跃(Error / NeedsDeci > Working > Done),组按最新写入时间 DESC(最新路径在前)。
fn build_sessions(rows: Vec<db::SessionRow>, now: u64, host_started_ms: u64) -> Vec<AgentSession> {
    let cutoff = now.saturating_sub(ACTIVE_WINDOW_MS);
    let mut groups: HashMap<String, Vec<(AgentStatus, db::SessionRow)>> = HashMap::new();
    for r in rows {
        let status = classify(&r, host_started_ms);
        // 进行中不受窗口限制(长任务 / 等输入不刷新时间戳);其余只在最后更新 30min 内显示。
        if matches!(status, AgentStatus::Done | AgentStatus::Error) && r.fresh_at < cutoff {
            continue;
        }
        let key = r
            .cwd
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("__no_cwd__:{}", r.session_id));
        groups.entry(key).or_default().push((status, r));
    }

    let mut sessions: Vec<(u64, AgentSession)> = groups
        .into_values()
        .map(|mut group| {
            group.sort_by_key(|(_, r)| r.fresh_at);
            let (_, primary) = group.last().expect("组非空");
            // 组内任一在跑 / 出错都拉起整组。WorkBuddy 不产 Offline,全局优先级在此与「最活跃」
            // 同序(Error > NeedsDeci > Working > Done),直接复用,不另写一份排序。
            let status = group
                .iter()
                .map(|(s, _)| *s)
                .max_by_key(|s| s.global_priority())
                .unwrap_or(AgentStatus::Done);
            let title = primary.title.clone().filter(|t| !t.is_empty());
            // 旧宿主的在途行是被重启打断的,不是「做完」:不拿它的标题当完成事件内容。
            // 同组若有真正结束的会话(非残留),用它,免得吞掉本组真实的完成事件。
            let assistant_msg = if is_stale_in_progress(primary, host_started_ms) {
                group
                    .iter()
                    .rev()
                    .find(|(st, r)| {
                        *st == AgentStatus::Done
                            && !is_stale_in_progress(r, host_started_ms)
                            && r.title.is_some()
                    })
                    .and_then(|(_, r)| r.title.clone())
            } else {
                title.clone()
            };
            (
                primary.fresh_at,
                AgentSession {
                    kind: AgentKind::WorkBuddy,
                    id: format!("Workbuddy:{}", primary.session_id),
                    native_id: primary.session_id.clone(),
                    cwd: primary.cwd.clone().map(PathBuf::from),
                    status,
                    label: Some(label_of(primary)),
                    last_user_msg: title.clone(),
                    last_assistant_msg: assistant_msg,
                },
            )
        })
        .collect();
    sessions.sort_by_key(|x| std::cmp::Reverse(x.0));
    sessions.into_iter().map(|(_, s)| s).collect()
}

/// DB 原始 status 是否处于进行中(与 SQL 预过滤共用 `IN_PROGRESS` 单一事实源)。
/// 只返回需要宿主启动时刻判真的状态;已结束 / 出错态返回 None。
fn in_progress_of(status: &str) -> Option<AgentStatus> {
    let raw = status.trim();
    IN_PROGRESS
        .iter()
        .find(|(name, _)| raw.eq_ignore_ascii_case(name))
        .map(|(_, st)| *st)
}

/// 进行中行是否出自旧宿主(最后活动早于当前宿主启动);已结束的行恒 false。
fn is_stale_in_progress(r: &db::SessionRow, host_started_ms: u64) -> bool {
    host_started_ms > 0 && r.activity_at < host_started_ms && in_progress_of(&r.status).is_some()
}

/// 单会话观测态(纯函数,按 DB 原始 status,大小写不敏感):
/// `failed` / `error` → Error;`working` / `planning` → Working;`pending` → NeedsDeci;
/// 其余(`completed` / `active` / `terminated` / 未知)→ Done。
///
/// 进行中只可能出自当前宿主:最后活动早于宿主启动(`host_started_ms`,0 = 未知则不判)的行是
/// 崩溃 / 强退的残留 → 按 Done(不会再产出完成事件,见 `build_sessions`)。
fn classify(r: &db::SessionRow, host_started_ms: u64) -> AgentStatus {
    if let Some(live) = in_progress_of(&r.status) {
        return if is_stale_in_progress(r, host_started_ms) {
            AgentStatus::Done
        } else {
            live
        };
    }
    let raw = r.status.trim();
    if raw.eq_ignore_ascii_case("failed") || raw.eq_ignore_ascii_case("error") {
        AgentStatus::Error
    } else {
        AgentStatus::Done
    }
}

/// 标签降级链(学 zcode「项目名优先」):
/// 1. **有项目**(cwd 存在且不是时间戳占位目录)→ cwd basename(如 `Asig`);
/// 2. **无项目**(WorkBuddy 给未开文件夹的会话自动建的时间戳目录,如
///    `~/WorkBuddy/2026-12-10-21-31-35`、`~/WorkBuddy/spaces/2026_12_10_22-45-37`,basename
///    无意义)→ 会话标题(自定义标题优先,其次自动题名);
/// 3. 兜底:session_id 前 8 字符。
fn label_of(r: &db::SessionRow) -> String {
    let project = r
        .cwd
        .as_deref()
        .and_then(|c| std::path::Path::new(c).file_name())
        .and_then(|n| n.to_str())
        .filter(|b| !b.is_empty() && !is_timestamp_folder(b));
    if let Some(p) = project {
        return p.to_string();
    }
    if let Some(t) = r.title.as_deref().filter(|t| !t.is_empty()) {
        return t.to_string();
    }
    r.session_id.chars().take(8).collect()
}

/// 目录名是否 WorkBuddy 自动生成的时间戳占位目录(两种实测格式,均 19 字符):
/// `YYYY-MM-DD-HH-MM-SS`(工作区默认目录)/ `YYYY_MM_DD_HH-MM-SS`(空间占位目录)。
fn is_timestamp_folder(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 19
        && [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18]
            .iter()
            .all(|&i| b[i].is_ascii_digit())
        // 日期段分隔符(4/7/10)三者一致且只可能是 `-` 或 `_`;时间段分隔符(13/16)固定 `-`。
        && matches!(b[4], b'-' | b'_')
        && b[7] == b[4]
        && b[10] == b[4]
        && b[13] == b'-'
        && b[16] == b'-'
}

// ---- CLI 探针(`probe-workbuddy`):复用 discover 的查询 + classify ----

/// 单会话诊断视图(probe 用)。
pub struct WorkbuddyProbe {
    pub session_id: String,
    pub label: String,
    pub status: AgentStatus,
    /// DB 原始 status(working / pending / completed / active / …)。
    pub raw_status: String,
    /// 最后一次状态迁移距 now 的秒数。
    pub activity_age_s: i64,
    /// 进行中但最后活动早于宿主启动(崩溃 / 强退的残留,已按 Done 处理)。
    pub stale: bool,
    pub title: Option<String>,
    pub cwd: Option<String>,
}

/// 探针:读真实 `~/.workbuddy`,每会话输出诊断 + 最终 status(供 CLI `probe-workbuddy`)。
/// 复用 `discover` 的查询 + `classify`(单一判定源)。宿主不活 / db 不存在 → 空。
pub fn probe() -> Vec<WorkbuddyProbe> {
    let Some(src) = WorkbuddySource::new() else {
        return Vec::new();
    };
    let Some((now, host_started_ms, rows)) = src.scan() else {
        return Vec::new();
    };
    rows.into_iter()
        .map(|r| WorkbuddyProbe {
            status: classify(&r, host_started_ms),
            activity_age_s: (now.saturating_sub(r.activity_at) / 1000) as i64,
            stale: is_stale_in_progress(&r, host_started_ms),
            label: label_of(&r),
            session_id: r.session_id.clone(),
            raw_status: r.status.clone(),
            title: r.title.clone(),
            cwd: r.cwd.clone(),
        })
        .collect()
}
