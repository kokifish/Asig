//! workbuddy 集成测试:判定与归并(`build_sessions` / `label_of`)直接喂判定输入行;
//! SQL 过滤(`db::recent_sessions`)用 in-memory sqlite(仿 workbuddy.db 最小 schema)。
//! 不碰真实 `~/.workbuddy`。

use super::*;
use rusqlite::{Connection, params};

const NOW: u64 = 10_000_000_000_000; // 固定 now(毫秒)
const HOUR: u64 = 3600 * 1000;
/// 宿主 3 小时前启动。
const HOST_STARTED: u64 = NOW - 3 * HOUR;

/// 一行判定输入;默认最后活动 = 最后写入 = NOW(刚发生)。
fn row(id: &str, status: &str) -> db::SessionRow {
    db::SessionRow {
        session_id: id.into(),
        cwd: None,
        title: None,
        status: status.into(),
        activity_at: NOW,
        fresh_at: NOW,
    }
}

fn with_cwd(mut r: db::SessionRow, cwd: &str) -> db::SessionRow {
    r.cwd = Some(cwd.into());
    r
}

fn with_title(mut r: db::SessionRow, title: &str) -> db::SessionRow {
    r.title = Some(title.into());
    r
}

/// 最后活动 / 最后写入都在 `ago_ms` 之前。
fn aged(mut r: db::SessionRow, ago_ms: u64) -> db::SessionRow {
    r.activity_at = NOW - ago_ms;
    r.fresh_at = NOW - ago_ms;
    r
}

fn ids(sessions: &[AgentSession]) -> Vec<&str> {
    sessions.iter().map(|s| s.native_id.as_str()).collect()
}

// ---- 状态映射 ----

#[test]
fn working_and_planning_are_working() {
    for raw in ["working", "planning", "Working", " working "] {
        assert_eq!(
            build_sessions(vec![row("s1", raw)], NOW, HOST_STARTED)[0].status,
            AgentStatus::Working,
            "raw={raw:?}"
        );
    }
}

#[test]
fn pending_is_needs_deci() {
    assert_eq!(
        build_sessions(vec![row("s1", "pending")], NOW, HOST_STARTED)[0].status,
        AgentStatus::NeedsDeci
    );
}

#[test]
fn failed_and_error_are_error() {
    for raw in ["failed", "error", "ERROR"] {
        assert_eq!(
            build_sessions(vec![row("s1", raw)], NOW, HOST_STARTED)[0].status,
            AgentStatus::Error,
            "raw={raw:?}"
        );
    }
}

#[test]
fn settled_and_unknown_statuses_are_done() {
    // `active` = 建会话时的空闲态;`terminated` = 用户中止(非失败);未知值兜底不误报。
    for raw in [
        "completed",
        "active",
        "terminated",
        "Completed",
        "bogus",
        "",
    ] {
        assert_eq!(
            build_sessions(vec![row("s1", raw)], NOW, HOST_STARTED)[0].status,
            AgentStatus::Done,
            "raw={raw:?}"
        );
    }
}

// ---- 时间窗口:进行中不设窗口、只认当前宿主 ----

#[test]
fn long_running_turn_outlives_window() {
    // 2026-12-10 实测回归:WorkBuddy 只在状态迁移时写 updated_at,长任务连跑 2h 该列不动。
    // 进行中的行不受 30min 窗口限制,否则在跑的任务会被误判成完成;同样老的已完成行则被滤掉。
    let sessions = build_sessions(
        vec![
            aged(row("long", "working"), 2 * HOUR),
            aged(row("old_done", "completed"), 2 * HOUR),
        ],
        NOW,
        HOST_STARTED,
    );
    assert_eq!(ids(&sessions), ["long"]);
    assert_eq!(sessions[0].status, AgentStatus::Working);
}

#[test]
fn pending_outlives_window() {
    // 等用户输入可以等几小时:只要晚于宿主启动就一直 🟠。
    let sessions = build_sessions(
        vec![aged(row("p", "pending"), 2 * HOUR + 29 * 60 * 1000)],
        NOW,
        HOST_STARTED,
    );
    assert_eq!(sessions[0].status, AgentStatus::NeedsDeci);
}

#[test]
fn settled_rows_outside_window_hidden() {
    let sessions = build_sessions(
        vec![
            aged(row("old_done", "completed"), ACTIVE_WINDOW_MS + 1),
            aged(row("old_err", "failed"), ACTIVE_WINDOW_MS + 1),
            aged(row("edge_done", "active"), ACTIVE_WINDOW_MS),
        ],
        NOW,
        HOST_STARTED,
    );
    assert_eq!(ids(&sessions), ["edge_done"]);
}

#[test]
fn stale_inflight_before_host_start_is_settled() {
    // WorkBuddy 重启只在内存里降级遗留行、不改写 DB:最后活动早于当前宿主启动的 working 行
    // 是崩溃 / 强退的残留 → 不再算在跑。
    let mut stale = row("stale", "working");
    stale.activity_at = HOST_STARTED - 1;
    stale.fresh_at = NOW; // 哪怕之后被改过标题等元数据(updated_at 刷新)也不算
    let sessions = build_sessions(vec![stale], NOW, HOST_STARTED);
    assert_eq!(
        sessions[0].status,
        AgentStatus::Done,
        "残留的 working 按 Done"
    );
    // 残留行再老于窗口 → 连显示都不显示。
    let mut old = row("old", "working");
    old.activity_at = HOST_STARTED - 1;
    old.fresh_at = NOW - ACTIVE_WINDOW_MS - 1;
    assert!(build_sessions(vec![old], NOW, HOST_STARTED).is_empty());
}

#[test]
fn stale_pending_before_host_start_is_settled() {
    // 等输入期间退出 WorkBuddy:重启后 DB 仍留着 pending(内存里已是空闲)→ 不得一直 🟠。
    let mut stale = row("p", "pending");
    stale.activity_at = HOST_STARTED - 1;
    let sessions = build_sessions(vec![stale], NOW, HOST_STARTED);
    assert_eq!(sessions[0].status, AgentStatus::Done);
}

#[test]
fn inflight_just_after_host_start_is_trusted() {
    let mut r = row("live", "working");
    r.activity_at = HOST_STARTED; // 宿主启动后的第一毫秒即合法
    assert_eq!(
        build_sessions(vec![r], NOW, HOST_STARTED)[0].status,
        AgentStatus::Working
    );
}

#[test]
fn unknown_host_start_keeps_inflight_trusted() {
    // 拿不到宿主启动时刻(0)→ 关闭「早于宿主启动即残留」判定,进行中照常显示。
    let sessions = build_sessions(vec![aged(row("w", "working"), 5 * HOUR)], NOW, 0);
    assert_eq!(sessions[0].status, AgentStatus::Working);
}

#[test]
fn stale_inflight_has_no_completion_event_content() {
    // 旧宿主残留的 working 行按 Done,但不能产出 `done: 标题` —— 任务是被打断的,不是完成的。
    let mut stale = with_title(row("stale", "working"), "被打断的任务");
    stale.activity_at = HOST_STARTED - 1;
    stale.fresh_at = NOW; // 元数据后来被改写 refreshed updated_at,行仍可见
    let sessions = build_sessions(vec![stale], NOW, HOST_STARTED);
    assert_eq!(sessions[0].status, AgentStatus::Done);
    assert!(sessions[0].last_assistant_msg.is_none());
    // 真正完成的会话照常带完成内容。
    let done = build_sessions(
        vec![with_title(row("done", "completed"), "已完成的任务")],
        NOW,
        HOST_STARTED,
    );
    assert_eq!(done[0].last_assistant_msg.as_deref(), Some("已完成的任务"));
}

#[test]
fn stale_primary_does_not_hide_a_real_completion_in_same_cwd() {
    // 同组两行:代表是旧宿主残留的 working(fresh 更新更晚),另一行真正完成 —— 完成事件内容
    // 应取真正完成的那行,不能被残留代表吞掉。
    let mut stale = with_title(with_cwd(row("stale", "working"), "/w/g"), "被打断的任务");
    stale.fresh_at = NOW;
    stale.activity_at = HOST_STARTED - 1;
    let done = with_title(
        with_cwd(aged(row("done", "completed"), 60_000), "/w/g"),
        "真的完成了",
    );
    let sessions = build_sessions(vec![done, stale], NOW, HOST_STARTED);
    assert_eq!(sessions.len(), 1, "同 cwd 仍聚合为一行");
    assert_eq!(sessions[0].native_id, "stale", "代表仍取最后写入者");
    assert_eq!(sessions[0].status, AgentStatus::Done);
    assert_eq!(
        sessions[0].last_assistant_msg.as_deref(),
        Some("真的完成了")
    );
}

#[test]
fn error_before_host_start_still_error() {
    // 出错是已发生的事实,与当前宿主无关(窗口内照常 🔴)。
    let mut r = row("e", "failed");
    r.activity_at = HOST_STARTED - 60_000;
    r.fresh_at = NOW - 60_000;
    assert_eq!(
        build_sessions(vec![r], NOW, HOST_STARTED)[0].status,
        AgentStatus::Error
    );
}

// ---- 归并:同 cwd 聚合 ----

#[test]
fn same_cwd_grouped_with_most_active_status() {
    let done = with_cwd(aged(row("done", "completed"), 60_000), "/w/g");
    let working = with_cwd(aged(row("working", "working"), 5 * 60_000), "/w/g");
    let sessions = build_sessions(vec![done, working], NOW, HOST_STARTED);
    assert_eq!(sessions.len(), 1, "同 cwd 聚合为一行");
    assert_eq!(
        sessions[0].status,
        AgentStatus::Working,
        "组内任一 Working 拉起整组"
    );
    assert_eq!(sessions[0].native_id, "done", "代表 = 最后写入最新者");
    assert_eq!(
        sessions[0].cwd.as_deref(),
        Some(std::path::Path::new("/w/g"))
    );
}

#[test]
fn group_error_outranks_working_and_pending() {
    let group = |status: &str| with_cwd(row(status, status), "/w/g");
    assert_eq!(
        build_sessions(vec![group("working"), group("failed")], NOW, HOST_STARTED)[0].status,
        AgentStatus::Error
    );
    assert_eq!(
        build_sessions(vec![group("working"), group("pending")], NOW, HOST_STARTED)[0].status,
        AgentStatus::NeedsDeci
    );
}

#[test]
fn groups_ordered_by_latest_write() {
    let older = with_cwd(aged(row("older", "completed"), 10 * 60_000), "/w/older");
    let newer = with_cwd(row("newer", "active"), "/w/newer");
    let sessions = build_sessions(vec![older, newer], NOW, HOST_STARTED);
    assert_eq!(ids(&sessions), ["newer", "older"]);
}

#[test]
fn no_cwd_sessions_not_merged() {
    let sessions = build_sessions(
        vec![row("a", "active"), row("b", "active")],
        NOW,
        HOST_STARTED,
    );
    assert_eq!(sessions.len(), 2, "cwd 缺失各成一组,不合并");
}

// ---- 标签 / 事件内容 ----

#[test]
fn label_project_cwd_wins_over_title() {
    // 有项目 → 项目名(cwd basename)优先,标题不用(学 Claude Code / Zcode 行)。
    let r = with_title(
        with_cwd(row("s1", "working"), "/Users/koki/git_space/Asig"),
        "某个标题",
    );
    assert_eq!(label_of(&r), "Asig");
}

#[test]
fn label_timestamp_placeholder_uses_title() {
    // 无项目:WorkBuddy 自动建的时间戳目录,basename 无意义 → 用会话标题。两种实测格式都认。
    for cwd in [
        "/Users/koki/WorkBuddy/2026-12-10-21-31-35",
        "/Users/koki/WorkBuddy/spaces/2026_12_10_22-45-37",
    ] {
        let r = with_title(with_cwd(row("s1", "active"), cwd), "调研智谱GLM模型并配置");
        assert_eq!(label_of(&r), "调研智谱GLM模型并配置", "cwd={cwd}");
    }
    // 形似但不是时间戳的目录名仍是项目名。
    for name in [
        "2026-12-10-21-31-3",   // 少一位
        "2026-12-10-21-31-355", // 多一位
        "2026_12_10-22-45-37",  // 混用分隔符
        "2026-12-1a-21-31-35",  // 非纯数字段
        "2026X12X10X22-45-37",  // 分隔符只可能是 - 或 _
    ] {
        let r = with_title(with_cwd(row("s1", "active"), &format!("/w/{name}")), "标题");
        assert_eq!(label_of(&r), name, "name={name}");
    }
}

#[test]
fn label_falls_back_to_title_then_sid() {
    assert_eq!(
        label_of(&with_title(row("s1", "active"), "无目录会话题名")),
        "无目录会话题名"
    );
    assert_eq!(label_of(&row("sid1234567890", "active")), "sid12345");
    // 根目录没有 basename → 同样降级到标题。
    assert_eq!(
        label_of(&with_title(with_cwd(row("s1", "active"), "/"), "根目录")),
        "根目录"
    );
}

#[test]
fn event_content_is_session_title() {
    // DB 不存消息正文:start / done 事件内容都取会话标题。
    let s = &build_sessions(
        vec![with_title(row("s1", "working"), "全面分析本项目")],
        NOW,
        HOST_STARTED,
    )[0];
    assert_eq!(s.last_user_msg.as_deref(), Some("全面分析本项目"));
    assert_eq!(s.last_assistant_msg.as_deref(), Some("全面分析本项目"));
    // 无标题(首轮尚未生成题名)→ 不记事件,不拿目录名充数。
    let s = &build_sessions(vec![row("s1", "working")], NOW, HOST_STARTED)[0];
    assert!(s.last_user_msg.is_none() && s.last_assistant_msg.is_none());
}

#[test]
fn empty_rows_yield_nothing() {
    assert!(build_sessions(Vec::new(), NOW, HOST_STARTED).is_empty());
}

// ---- SQL 过滤(仿 workbuddy.db 最小 schema)----

fn mem_db() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE sessions (
            id TEXT PRIMARY KEY, cwd TEXT NOT NULL, title TEXT, custom_title TEXT,
            status TEXT NOT NULL DEFAULT 'Pending', created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL, last_activity_at INTEGER, deleted_at INTEGER,
            transport TEXT NOT NULL DEFAULT 'local');",
    )
    .unwrap();
    conn
}

/// 种一个会话:状态 / transport / 删除标记 / 最后写入(距 NOW 的毫秒)/ 最后活动 / 标题。
#[allow(clippy::too_many_arguments)]
fn session(
    conn: &Connection,
    id: &str,
    status: &str,
    transport: &str,
    deleted_at: Option<i64>,
    age_ms: i64,
    last_activity_age_ms: Option<i64>,
    title: Option<&str>,
    custom_title: Option<&str>,
) {
    conn.execute(
        "INSERT INTO sessions(id, cwd, title, custom_title, status, created_at, updated_at,
            last_activity_at, deleted_at, transport)
         VALUES(?1, '/w/p', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            id,
            title,
            custom_title,
            status,
            NOW as i64 - 10 * HOUR as i64,
            NOW as i64 - age_ms,
            last_activity_age_ms.map(|a| NOW as i64 - a),
            deleted_at,
            transport,
        ],
    )
    .unwrap();
}

fn db_ids(conn: &Connection, now: u64) -> Vec<String> {
    let mut ids: Vec<String> = db::recent_sessions(conn, now - ACTIVE_WINDOW_MS)
        .unwrap()
        .into_iter()
        .map(|r| r.session_id)
        .collect();
    ids.sort(); // 查询不带 ORDER BY,比较前先排序
    ids
}

#[test]
fn query_keeps_local_alive_rows_in_window() {
    let conn = mem_db();
    let age = ACTIVE_WINDOW_MS as i64;
    session(
        &conn,
        "done",
        "active",
        "local",
        None,
        age,
        Some(age),
        None,
        None,
    );
    session(
        &conn,
        "err",
        "failed",
        "local",
        None,
        5_000,
        Some(5_000),
        None,
        None,
    );
    assert_eq!(db_ids(&conn, NOW), ["done", "err"]);
}

#[test]
fn query_hides_foreign_deleted_archived_and_old_rows() {
    let conn = mem_db();
    session(
        &conn,
        "cloud",
        "working",
        "cloud",
        None,
        0,
        Some(0),
        None,
        None,
    );
    session(
        &conn,
        "deleted",
        "working",
        "local",
        Some(NOW as i64),
        0,
        Some(0),
        None,
        None,
    );
    session(
        &conn,
        "archived",
        "ARCHIVED",
        "local",
        None,
        0,
        Some(0),
        None,
        None,
    );
    session(
        &conn,
        "old_done",
        "completed",
        "local",
        None,
        ACTIVE_WINDOW_MS as i64 + 1,
        None,
        None,
        None,
    );
    // deleted_at 负数 = 未删除(云端会话默认 -1),不能当成已删除。
    session(
        &conn,
        "neg_deleted",
        "active",
        "local",
        Some(-1),
        0,
        Some(0),
        None,
        None,
    );
    assert_eq!(db_ids(&conn, NOW), ["neg_deleted"]);
}

#[test]
fn query_keeps_in_progress_rows_regardless_of_age() {
    // 进行中的行可能很旧(长任务不刷新时间戳),必须取回交给上层按宿主启动时刻判真伪。
    let conn = mem_db();
    for (id, status) in [("w", "working"), ("p1", "planning"), ("p2", "pending")] {
        session(
            &conn,
            id,
            status,
            "local",
            None,
            6 * HOUR as i64,
            None,
            None,
            None,
        );
    }
    assert_eq!(db_ids(&conn, NOW), ["p1", "p2", "w"]);
}

#[test]
fn query_merges_title_and_timestamps() {
    let conn = mem_db();
    // 自定义标题优先;缺失时退回自动题名;空白标题视同没有。last_activity_at 缺失时退回 updated_at。
    session(
        &conn,
        "custom",
        "active",
        "local",
        None,
        1_000,
        None,
        Some("自动题名"),
        Some("自定义标题"),
    );
    session(
        &conn,
        "auto",
        "active",
        "local",
        None,
        2_000,
        Some(5_000),
        Some(" 自动题名 "),
        None,
    );
    session(
        &conn,
        "blank",
        "active",
        "local",
        None,
        3_000,
        None,
        Some("  "),
        Some(""),
    );
    let rows: Vec<db::SessionRow> = db::recent_sessions(&conn, NOW - ACTIVE_WINDOW_MS).unwrap();
    let find = |id: &str| rows.iter().find(|r| r.session_id == id).unwrap();
    assert_eq!(find("custom").title.as_deref(), Some("自定义标题"));
    // 最后活动早于最后写入时两者各取所用:activity = 活动时刻,fresh = 较大者。
    assert_eq!(find("custom").activity_at, NOW - 1_000);
    assert_eq!(find("auto").title.as_deref(), Some("自动题名"));
    assert_eq!(find("auto").activity_at, NOW - 5_000);
    assert_eq!(find("auto").fresh_at, NOW - 2_000);
    assert_eq!(find("blank").title, None);
}

#[test]
fn missing_table_is_query_error() {
    // schema 不符(缺表)→ Err,由调用方 warn + 当作没有会话(不 panic)。
    let conn = Connection::open_in_memory().unwrap();
    assert!(db::recent_sessions(&conn, 0).is_err());
}

// ---- 合成端到端:临时目录 + 真 sqlite 文件 + 真注册表 → 完整 discover ----

/// 临时 `.workbuddy` 根:磁盘上真建 `workbuddy.db`(最小 schema)与 `sessions/<pid>.json` 注册表,
/// 让测试走完整 `discover()`(宿主探测 → 只读打开文件 → SQL → 判定归并),而不是只测纯函数。
struct Fixture {
    root: PathBuf,
    db_path: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "asig_wb_e2e_{tag}_{}_{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sessions")).unwrap();
        let db_path = root.join("workbuddy.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (
                id TEXT PRIMARY KEY, cwd TEXT NOT NULL, title TEXT, custom_title TEXT,
                status TEXT NOT NULL DEFAULT 'Pending', created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL, last_activity_at INTEGER, deleted_at INTEGER,
                transport TEXT NOT NULL DEFAULT 'local');",
        )
        .unwrap();
        drop(conn);
        Self { root, db_path }
    }

    fn source(&self) -> WorkbuddySource {
        // 测试模块是 workbuddy 的子模块,可直接构造私有字段(绕过 new() 的 `~/.workbuddy` 路径)。
        WorkbuddySource {
            root: self.root.clone(),
            db_path: self.db_path.clone(),
        }
    }

    /// 把本进程登记成宿主(真实字段:pid + startedAt;内核启动时刻必早于刚写入的会话行)。
    fn register_self(&self) {
        let registration = format!(
            "{{\"pid\":{},\"startedAt\":{},\"kind\":\"interactive\"}}",
            std::process::id(),
            crate::sys::now_ms()
        );
        std::fs::write(
            self.root
                .join("sessions")
                .join(format!("{}.json", std::process::id())),
            registration,
        )
        .unwrap();
    }

    fn unregister_self(&self) {
        let _ = std::fs::remove_file(
            self.root
                .join("sessions")
                .join(format!("{}.json", std::process::id())),
        );
    }

    fn add(&self, id: &str, status: &str, cwd: &str, age_ms: i64) {
        let conn = Connection::open(&self.db_path).unwrap();
        session(&conn, id, status, "local", None, 0, Some(0), None, None);
        // `session()` 用纯函数测试的固定 NOW(2286 年),这里必须改成真实当前时间,否则
        // 「2 小时前」在真实时钟看来是未来,宿主启动时刻的残留判定会失效。cwd 也各给一个,
        // 避免同 cwd 合并不便于逐行断言。
        let now = crate::sys::now_ms() as i64;
        conn.execute(
            "UPDATE sessions SET cwd = ?2, created_at = ?3, updated_at = ?4, last_activity_at = ?5
             WHERE id = ?1",
            params![id, cwd, now - 10 * HOUR as i64, now - age_ms, now - age_ms],
        )
        .unwrap();
        drop(conn);
    }
}

#[test]
fn discover_end_to_end_pending_and_idle_and_host_dead() {
    let fx = Fixture::new("states");
    fx.register_self();
    fx.add("waiting", "pending", "/w/waiting", 0); // 等用户授权 / 输入
    fx.add("idle", "active", "/w/idle", 60_000); // 空闲
    let sessions = AgentSource::discover(&fx.source());
    assert_eq!(sessions.len(), 2);
    assert_eq!(
        sessions
            .iter()
            .find(|s| s.native_id == "waiting")
            .map(|s| s.status),
        Some(AgentStatus::NeedsDeci),
        "pending 必须走完整 discover 仍判 🟠(只读代码推断不够,这条实测)"
    );
    assert_eq!(
        sessions
            .iter()
            .find(|s| s.native_id == "idle")
            .map(|s| s.status),
        Some(AgentStatus::Done)
    );
    // 宿主退出(注册表被删)→ 整 source 空,不再显示任何会话。
    fx.unregister_self();
    assert!(AgentSource::discover(&fx.source()).is_empty());
    let _ = std::fs::remove_dir_all(&fx.root);
}

#[cfg(target_os = "macos")]
#[test]
fn discover_end_to_end_stale_inflight_from_previous_host_is_settled() {
    // 模拟旧宿主被强杀:DB 留着 2 小时前的 working 行,当前宿主刚启动 → 该行不可能在跑。
    // 非 macOS 无内核启动时刻(guard 关闭),故只在本平台断言。
    let fx = Fixture::new("stale");
    fx.register_self();
    // 活动停在 2 小时前(早于当前测试进程启动),但之后有元数据写入刷新了 updated_at —— 若没有
    // 宿主启动时刻这道判定,这行会被当成「刚更新的在跑会话」一直显示黄色。
    fx.add("stale", "working", "/w/stale", 2 * HOUR as i64);
    let conn = Connection::open(&fx.db_path).unwrap();
    conn.execute(
        "UPDATE sessions SET updated_at = ?1 WHERE id = 'stale'",
        params![crate::sys::now_ms() as i64],
    )
    .unwrap();
    drop(conn);
    let sessions = AgentSource::discover(&fx.source());
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].status, AgentStatus::Done);
    let _ = std::fs::remove_dir_all(&fx.root);
}

// ---- 端到端探针(手动,对真实数据)----

/// 对 `ASIG_WORKBUDDY_ROOT` 指向的真实目录跑完整 `discover`(宿主探测 → 查询 → 判定归并)并
/// 打印每行;结果随当时的会话状态而变,故只打印不断言。同 `hermes::tests::probe_env` 的用法:
/// `ASIG_WORKBUDDY_ROOT=$HOME/.workbuddy cargo test -p agent-light-core workbuddy -- --ignored --nocapture`
#[test]
#[ignore]
fn probe_env_discovers_sessions() {
    if std::env::var_os("ASIG_WORKBUDDY_ROOT").is_none() {
        eprintln!("未设 ASIG_WORKBUDDY_ROOT,跳过");
        return;
    }
    let src = WorkbuddySource::new().expect("WorkbuddySource::new");
    eprintln!("host_started_at = {:?}", src.host_started_at());
    let sessions = AgentSource::discover(&src);
    eprintln!("=== discover 返回 {} 个会话 ===", sessions.len());
    for s in &sessions {
        eprintln!(
            "  {} [{:?}] label={} cwd={:?} user={:?} assistant={:?}",
            s.id,
            s.status,
            s.display_label(),
            s.cwd,
            s.last_user_msg,
            s.last_assistant_msg
        );
    }
}
