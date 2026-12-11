//! `~/.workbuddy/workbuddy.db` 只读查询:近期本地会话(`sessions` 表,WorkBuddy daemon 持续写)。
//!
//! `status` 是 WorkBuddy 自己的任务状态机在每次迁移时落盘的值(非 UI 推断):
//! `planning` / `working` / `pending`(等用户输入 / 授权 / 回答提问)/ `completed` / `failed` /
//! `error` / `terminated` / `archived`,外加建会话时写的 `active`(尚未跟踪到任务状态的空闲态)。

use super::IN_PROGRESS;
use rusqlite::{Connection, Row};

/// 单会话扁平视图(`sessions` 表的判定输入)。
pub(crate) struct SessionRow {
    pub(crate) session_id: String,
    pub(crate) cwd: Option<String>,
    /// 会话标题:自定义标题优先,其次 WorkBuddy 自动题名;都无 → None。
    pub(crate) title: Option<String>,
    /// DB 原始 status。
    pub(crate) status: String,
    /// 最后一次任务状态迁移的时刻(回合开始 / 等输入 / 回合结束;毫秒)。
    pub(crate) activity_at: u64,
    /// 行的最后写入时刻(毫秒;含标题 / 元数据更新)。
    pub(crate) fresh_at: u64,
}

/// 取活跃窗口内的会话 + 全部进行中的会话(后者可能很旧,由上层判真伪)。
///
/// 只取本机(`transport = 'local'`)、未删除(`deleted_at` 为空或负数)、未归档的行。时间列本就是
/// 毫秒,不换算。`cutoff_ms` = 活跃窗口下界(毫秒)。进行中状态由 `super::IN_PROGRESS` 提供,
/// 与上层判定共享同一份,避免两处手写同一状态集而漂移。
pub(crate) fn recent_sessions(
    conn: &Connection,
    cutoff_ms: u64,
) -> rusqlite::Result<Vec<SessionRow>> {
    // 仅由硬编码常量拼成,无外部输入,不存在 SQL 注入。
    let in_progress = IN_PROGRESS
        .iter()
        .map(|(raw, _)| format!("'{raw}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut stmt = conn.prepare(&format!(
        "SELECT s.id, s.cwd,
                COALESCE(NULLIF(TRIM(s.custom_title), ''), NULLIF(TRIM(s.title), '')) AS title,
                COALESCE(s.status, '') AS status,
                COALESCE(s.last_activity_at, s.updated_at) AS activity_at,
                MAX(s.updated_at, COALESCE(s.last_activity_at, 0)) AS fresh_at
         FROM sessions s
         WHERE s.transport = 'local'
           AND (s.deleted_at IS NULL OR s.deleted_at < 0)
           AND LOWER(COALESCE(s.status, '')) <> 'archived'
           AND (LOWER(COALESCE(s.status, '')) IN ({in_progress})
                OR MAX(s.updated_at, COALESCE(s.last_activity_at, 0)) >= ?1)",
    ))?;
    let rows = stmt.query_map([cutoff_ms as i64], map_row)?;
    Ok(rows.filter_map(Result::ok).collect())
}

fn map_row(r: &Row) -> rusqlite::Result<SessionRow> {
    Ok(SessionRow {
        session_id: r.get::<_, String>(0)?,
        cwd: r.get::<_, Option<String>>(1)?,
        title: r.get::<_, Option<String>>(2)?,
        status: r.get::<_, String>(3)?,
        activity_at: r.get::<_, i64>(4)?.max(0) as u64,
        fresh_at: r.get::<_, i64>(5)?.max(0) as u64,
    })
}
