//! 用户可配置的设置(灯大小 + 各状态样式)。serde 持久化,UI 无关、可移植。
//!
//! 默认值 = status.rs 里 `AgentStatus::light()` 的硬编码映射(5 个真实状态)
//! 以及 Done-Notification 的内置默认(浅蓝快速呼吸)。一旦写入配置文件,app 层就
//! 改读 `Settings::light(&snap)`,不再用硬编码。

use crate::Snapshot;
use crate::persist;
use crate::source::AgentKind;
use crate::status::{AgentStatus, Color, LightAnim};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 灯效类型(与 `LightAnim` 的变体对应,但去掉了 color/period —— 那俩放 `StateStyle`)。
/// 共 3 种:快闪 / 慢闪 / 呼吸都是 `Pulse`(只是周期不同),故无独立 Blink。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anim {
    Steady,
    /// 兼容旧配置文件里写过的 `blink` —— 旧值一律按呼吸(Pulse)解释。
    #[serde(alias = "blink")]
    Pulse,
    Ripple,
}

/// 渐变层数(信号灯圆点同心圆分层)的合法范围与默认。存的是「slider 值」0..=4:
/// 0=纯色单层(等价历史行为)、1=两层(外层 α=0.5)、2=三层(中 2/3·外 1/3)……
/// 实际层数 L=layers+1,第 k 层(k=0 中心)透明度 α=1−k/L。app 层 slider 以 MIN/MAX 为边界,
/// 渲染层 draw_rect 据此画等距同心环;仅作用于浮窗圆点本体,菜单栏图标不分级。
pub const GRADIENT_LAYERS_MIN: u8 = 0;
pub const GRADIENT_LAYERS_MAX: u8 = 4;
pub const GRADIENT_LAYERS_DEFAULT: u8 = 2;

/// 单个状态的可配置样式:颜色 + 动画 + 周期 + 渐变层数。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateStyle {
    pub color: Color,
    pub anim: Anim,
    /// 动画周期(ms)。Steady 时无意义,置 0。
    pub period_ms: u32,
    /// 渐变层数(slider 值 0..=4,见 `status::GRADIENT_LAYERS_*`)。浮窗圆点据此画 layers+1 同心环;
    /// 旧配置缺此字段 → 默认 2(三层渐变)。
    #[serde(default = "default_gradient_layers")]
    pub gradient_layers: u8,
}

/// 用户从常亮(Steady)切到动态动画时,若周期为 0 补的默认周期(ms)。仅 `StateStyle::set_anim` 用;
/// 渲染层 `to_light` 另有下限保护(Pulse≥200 / Ripple≥400),故此值安全。
pub const DEFAULT_PERIOD_MS: u32 = 1000;

impl StateStyle {
    /// 反向:从内核硬编码的 `LightAnim` 构造(用于派生 5 个真实状态的默认样式)。
    fn from_light(la: LightAnim) -> Self {
        // LightAnim 不带渐变层数(那是正交的圆点绘制规格),派生默认样式时回填默认层数。
        let (color, anim, period_ms) = match la {
            LightAnim::Steady { color } => (color, Anim::Steady, 0),
            LightAnim::Pulse { color, period_ms } => (color, Anim::Pulse, period_ms),
            LightAnim::Ripple { color, period_ms } => (color, Anim::Ripple, period_ms),
        };
        Self {
            color,
            anim,
            period_ms,
            gradient_layers: GRADIENT_LAYERS_DEFAULT,
        }
    }

    /// 正向:翻译成内核的 `LightAnim`(带周期下限保护,避免过快)。不含渐变层数——
    /// 那是正交的圆点绘制规格,由 `layers()` 单独取,经 `set_light` 参数传入浮窗。
    pub fn to_light(self) -> LightAnim {
        match self.anim {
            Anim::Steady => LightAnim::Steady { color: self.color },
            Anim::Pulse => LightAnim::Pulse {
                color: self.color,
                period_ms: self.period_ms.max(200),
            },
            Anim::Ripple => LightAnim::Ripple {
                color: self.color,
                period_ms: self.period_ms.max(400),
            },
        }
    }

    /// 渐变层数(slider 值,clamp 到合法范围)。浮窗 drawRect 据此画 layers+1 同心环。
    pub fn layers(self) -> u8 {
        self.gradient_layers
            .clamp(GRADIENT_LAYERS_MIN, GRADIENT_LAYERS_MAX)
    }

    /// 设动画;离开常亮(Steady)且当前无周期时,补默认周期(用户从常亮切到动态有个合理起点)。
    pub fn set_anim(&mut self, anim: Anim) {
        self.anim = anim;
        if anim != Anim::Steady && self.period_ms == 0 {
            self.period_ms = DEFAULT_PERIOD_MS;
        }
    }
}

/// 界面语言。默认中文。serde 持久化,切换后整个 Settings Panel 重绘。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Lang {
    #[default]
    Zh,
    En,
}

/// 界面外观主题(跟随系统 / 深色 / 浅色)。默认跟随系统。serde 持久化;
/// 切换后 app 层立即设 `NSApp.appearance` 并触发重绘。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    FollowSystem,
    Dark,
    Light,
}

/// 可配置灯效的键:5 个真实 `AgentStatus` + Done-Notification(派生态,非真实状态)。
/// 用它统一做 `Settings` 的键 + Settings Panel 的行,避免给 Done-Notification 特判。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StyleKey {
    Done,
    Working,
    NeedsDeci,
    Error,
    Offline,
    /// Done-Notification:别的态刚转入 Done 的窗口期内的覆盖灯效。
    DoneNotif,
}

impl StyleKey {
    /// Settings Panel 里的固定顺序(与下拉 tag 编码一致;app_delegate 解码也用它)。
    pub const ALL: [Self; 6] = [
        Self::Done,
        Self::Working,
        Self::NeedsDeci,
        Self::Error,
        Self::Offline,
        Self::DoneNotif,
    ];

    /// 内置默认样式。5 个真实状态派生自 `AgentStatus::light()`(单一事实源);
    /// Done-Notification 默认 = 浅蓝快速呼吸(内置于 `StyleKey::default_style`)。
    pub fn default_style(self) -> StateStyle {
        match self {
            Self::DoneNotif => StateStyle {
                color: Color::LightBlue,
                anim: Anim::Pulse,
                period_ms: 450,
                gradient_layers: GRADIENT_LAYERS_DEFAULT,
            },
            Self::Done => StateStyle::from_light(AgentStatus::Done.light()),
            Self::Working => StateStyle::from_light(AgentStatus::Working.light()),
            Self::NeedsDeci => StateStyle::from_light(AgentStatus::NeedsDeci.light()),
            Self::Error => StateStyle::from_light(AgentStatus::Error.light()),
            Self::Offline => StateStyle::from_light(AgentStatus::Offline.light()),
        }
    }
}

impl From<AgentStatus> for StyleKey {
    fn from(s: AgentStatus) -> Self {
        match s {
            AgentStatus::Done => Self::Done,
            AgentStatus::Working => Self::Working,
            AgentStatus::NeedsDeci => Self::NeedsDeci,
            AgentStatus::Error => Self::Error,
            AgentStatus::Offline => Self::Offline,
        }
    }
}

/// Signal Light 浮窗位置(全局屏幕坐标 + 所在屏幕 ID)。用于跨启动记忆。
/// `screen_id` 是 CGDirectDisplayID;恢复时按它定位上次所在的屏幕,若该屏已断开
/// 则回退到主屏左上角默认位。`0` 表示未知屏幕。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LightPosition {
    pub x: f64,
    pub y: f64,
    pub screen_id: u32,
}

/// Done-Notification 持续时间(秒)的合法范围与默认。app 层 slider 与内核读取共用同一组
/// 常量:slider 以 MIN/MAX 为边界,内核 poll 据 DEFAULT 兜底、读取时 clamp 到此范围。
pub const DONE_NOTIF_DURATION_MIN_S: u32 = 5;
pub const DONE_NOTIF_DURATION_MAX_S: u32 = 60;
pub const DONE_NOTIF_DURATION_DEFAULT_S: u32 = 30;

/// 浮窗圆点直径(px)的合法范围与默认。app 层 slider 以 MIN/MAX 为边界、changeSize 读取时
/// clamp 到此范围,默认值兜底 —— slider 与 clamp 共用同一组常量,避免边界两处分写而漂移。
pub const DOT_SIZE_MIN_PX: u32 = 20;
pub const DOT_SIZE_MAX_PX: u32 = 80;
pub const DOT_SIZE_DEFAULT_PX: u32 = 60;

/// 全部设置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    /// 浮窗圆点直径(px)。app 层据此重绘。旧配置缺字段 → 默认值。
    #[serde(default = "default_dot_size")]
    pub dot_size: u32,
    /// 各「可配置灯效键」的样式。缺某键时回退到 `StyleKey::default_style()`。
    /// 旧配置缺字段 → 空 map(逐键回默认,行为等同内置默认)。
    #[serde(default)]
    pub styles: HashMap<StyleKey, StateStyle>,
    /// Signal Light 浮窗位置(跨启动记忆)。缺省(None)→ 主屏左上角默认位。
    #[serde(default)]
    pub light_pos: Option<LightPosition>,
    /// 轮询间隔(ms)。DEV.md 默认 3s。app 层据此重排 tick 定时器。
    #[serde(default = "default_poll_interval_ms")]
    pub poll_interval_ms: u32,
    /// 界面语言。默认中文。
    #[serde(default)]
    pub lang: Lang,
    /// 界面外观主题。默认跟随系统。
    #[serde(default)]
    pub theme: Theme,
    /// Done-Notification 持续时间(秒)。别的态转入 Done 后,该秒数内显示 DoneNotif 灯效。
    /// 默认 30(`DONE_NOTIF_DURATION_DEFAULT_S`),合法范围 5–60。serde 持久化。
    #[serde(default = "default_done_notif_duration_s")]
    pub done_notif_duration_s: u32,
    /// 启用的 agent 列表(General 多选块,选中=监控该 Agent)。默认全部启用 ——
    /// 旧配置无此字段 → 全开,保持现有行为不变。
    #[serde(default = "default_enabled_agents")]
    pub enabled_agents: Vec<AgentKind>,
    /// 转入这些状态时弹 macOS 系统通知(General 多选)。默认 [NeedsDeci, Error] ——
    /// 旧配置无此字段 → 回默认。
    #[serde(default = "default_notify_on")]
    pub notify_on: Vec<AgentStatus>,
    /// 全屏(原生 + 非原生视频)时自动隐藏浮窗窗口。默认 true。serde 持久化。
    #[serde(default = "default_hide_in_fullscreen")]
    pub hide_in_fullscreen: bool,
    /// 开机自启动(LaunchAgent plist)。默认 false。on → app 写
    /// ~/Library/LaunchAgents/com.kokifish.asig.plist,下次登录 launchd `open` 启动;
    /// off → 删 plist(实现见 app/launch.rs,零成本、不依赖 SMAppService)。
    #[serde(default)]
    pub launch_at_login: bool,
    /// 浮窗点击穿透(开=锁定不可拖动,点事件穿透到下层)。默认 true。曾只是 app 层
    /// 运行时 ivar,重启即丢 —— 现持久化;旧配置缺字段 → true,保持既有默认行为。
    #[serde(default = "default_click_through")]
    pub click_through: bool,
    /// 悬浮灯展示开关(Drop-down「悬浮灯」勾选框;false = 收起悬浮灯窗口,仅留菜单栏灯)。
    /// 默认 true;旧配置缺字段 → true,保持既有默认行为。
    #[serde(default = "default_show_light")]
    pub show_light: bool,
    /// 配置 schema 版本(留迁移口子)。老配置缺此字段 → 默认 1(= 从头逐版迁移),不影响加载;
    /// 当前迁移到 v3(v2 补 Zcode / v3 补 WorkBuddy)。
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
}

fn default_poll_interval_ms() -> u32 {
    3000
}

fn default_done_notif_duration_s() -> u32 {
    DONE_NOTIF_DURATION_DEFAULT_S
}

fn default_enabled_agents() -> Vec<AgentKind> {
    AgentKind::IMPLEMENTED.to_vec()
}

fn default_notify_on() -> Vec<AgentStatus> {
    vec![AgentStatus::NeedsDeci, AgentStatus::Error]
}

fn default_hide_in_fullscreen() -> bool {
    true
}

fn default_schema_version() -> u32 {
    1
}

fn default_dot_size() -> u32 {
    DOT_SIZE_DEFAULT_PX
}

fn default_click_through() -> bool {
    true
}

fn default_show_light() -> bool {
    true
}

fn default_gradient_layers() -> u8 {
    GRADIENT_LAYERS_DEFAULT
}

impl Default for Settings {
    fn default() -> Self {
        let styles = StyleKey::ALL
            .iter()
            .map(|&k| (k, k.default_style()))
            .collect();
        Self {
            dot_size: DOT_SIZE_DEFAULT_PX,
            styles,
            light_pos: None,
            poll_interval_ms: default_poll_interval_ms(),
            lang: Lang::default(),
            theme: Theme::default(),
            done_notif_duration_s: default_done_notif_duration_s(),
            enabled_agents: default_enabled_agents(),
            notify_on: default_notify_on(),
            hide_in_fullscreen: default_hide_in_fullscreen(),
            launch_at_login: false,
            click_through: default_click_through(),
            show_light: default_show_light(),
            schema_version: 1,
        }
    }
}

impl Settings {
    /// 把浮窗圆点直径(px)clamp 到合法范围 [DOT_SIZE_MIN_PX, DOT_SIZE_MAX_PX]。
    /// 关联函数(无 self):MIN/MAX 是常量,app 层 slider 边界仍直接用常量。
    pub fn dot_size_clamp(v: u32) -> u32 {
        v.clamp(DOT_SIZE_MIN_PX, DOT_SIZE_MAX_PX)
    }

    /// 把 Done-Notification 持续时间(秒)clamp 到合法范围
    /// [DONE_NOTIF_DURATION_MIN_S, DONE_NOTIF_DURATION_MAX_S]。关联函数(无 self)。
    pub fn done_notif_clamp(v: u32) -> u32 {
        v.clamp(DONE_NOTIF_DURATION_MIN_S, DONE_NOTIF_DURATION_MAX_S)
    }

    /// Hz → 动画周期(ms):Speed slider 用(2Hz→500ms / 0.5Hz→2000ms)。关联函数(无 self);
    /// 下限 1ms 防除零/极值。渲染层 `to_light` 另有下限保护。
    pub fn hz_to_period_ms(hz: f64) -> u32 {
        (1000.0 / hz).round().max(1.0) as u32
    }

    /// 重置某状态样式为内置默认(覆盖式,非填补)。DoneNotif 一并回默认持续时间 ——
    /// 它虽是独立字段,但归 DoneNotif 状态页,reset 该页应连带。
    pub fn reset_style(&mut self, key: StyleKey) {
        self.styles.insert(key, key.default_style());
        if key == StyleKey::DoneNotif {
            self.done_notif_duration_s = DONE_NOTIF_DURATION_DEFAULT_S;
        }
    }

    /// 重置 General 页字段(灯大小/轮询/主题/agent/通知/全屏隐藏/点击穿透)为默认。**不动**
    /// 语言、各状态样式、DoneNotif 时长、浮窗位置、开机自启(归各自页面 / 持久态)。默认值取
    /// 与 `Default` 同源的常量/函数,保持单一事实源(不重新构造整个 Settings,免无谓 HashMap
    /// 分配)。
    pub fn reset_general_fields(&mut self) {
        self.dot_size = DOT_SIZE_DEFAULT_PX;
        self.poll_interval_ms = default_poll_interval_ms();
        self.theme = Theme::default();
        self.enabled_agents = default_enabled_agents();
        self.notify_on = default_notify_on();
        self.hide_in_fullscreen = default_hide_in_fullscreen();
        self.click_through = default_click_through();
    }

    /// 加载后归一化:把可被手改 settings.json 绕过的数值字段 clamp 到合法范围,并过滤保留但
    /// 未实现的 `AgentKind`(CodeBuddy/Trae —— 否则 `build_sources` 静默不监控,用户在 chip 看不出
    /// 原因)。仅在 `load` 后调一次;Default 出身的值本就合法,调也无副作用。
    fn normalize(&mut self) {
        self.dot_size = Self::dot_size_clamp(self.dot_size);
        self.done_notif_duration_s = Self::done_notif_clamp(self.done_notif_duration_s);
        // 轮询间隔下限 1s:防手改成亚秒值让 tick 疯跑(打破 <1% CPU 目标)。无上限——
        // 大间隔只让响应变慢,不损 CPU;UI 预设最大 15s,用户可手改更大。
        self.poll_interval_ms = self.poll_interval_ms.max(1000);
        // 新增 agent 的配置迁移:serde default 只对**缺失**的 enabled_agents 触发;老配置里
        // 该字段已存在 → 新 agent 不会自动进(chip 看不到、监控也不跑)。按 schema 版本逐版
        // 补上(用户此后可在设置里手动关);已迁移过的版本幂等跳过。
        for (version, kind) in [(2, AgentKind::Zcode), (3, AgentKind::WorkBuddy)] {
            if self.schema_version < version {
                if !self.enabled_agents.contains(&kind) {
                    self.enabled_agents.push(kind);
                }
                self.schema_version = version;
            }
        }
        self.enabled_agents
            .retain(|k| AgentKind::IMPLEMENTED.contains(k));
    }

    /// 某个键对应的样式。配置缺失时回退到内置默认。
    pub fn style_for(&self, key: StyleKey) -> StateStyle {
        self.styles
            .get(&key)
            .copied()
            .unwrap_or_else(|| key.default_style())
    }

    /// 某个真实状态对应的灯效。
    #[cfg(test)]
    pub fn light_for(&self, s: AgentStatus) -> LightAnim {
        self.style_for(StyleKey::from(s)).to_light()
    }

    /// 某个真实状态对应的渐变层数。
    #[cfg(test)]
    pub fn layers_for(&self, s: AgentStatus) -> u8 {
        self.style_for(StyleKey::from(s)).layers()
    }

    /// 一次快照对应的状态键:Done-Notification 优先于 global(灯效与渐变层数同此规则)。
    fn style_key_of(&self, snap: &Snapshot) -> StyleKey {
        if snap.done_notif {
            StyleKey::DoneNotif
        } else {
            StyleKey::from(snap.global)
        }
    }

    /// 一次快照应渲染的灯效。
    pub fn light(&self, snap: &Snapshot) -> LightAnim {
        self.style_for(self.style_key_of(snap)).to_light()
    }

    /// 一次快照应渲染的渐变层数。
    pub fn layers(&self, snap: &Snapshot) -> u8 {
        self.style_for(self.style_key_of(snap)).layers()
    }

    /// 从 `~/Library/Application Support/Asig/settings.json` 读。**不 panic**:
    /// 无文件 → 静默默认(首次运行);权限/IO 错 → `log::warn` + 默认;
    /// JSON 损坏 → 备份成 `settings.json.bad` + `log::warn` + 默认。语义见 `persist::load_or_default`。
    pub fn load() -> Self {
        let Some(path) = persist::app_support_path("settings.json") else {
            return Self::default();
        };
        let mut s: Self = persist::load_or_default(&path);
        s.normalize();
        s
    }

    /// 写回配置文件(原子写:`<path>.tmp → rename`)。**不 panic**,失败 `log::warn` ——
    /// 磁盘满/权限错时改动「看似生效但不落盘」会害调试,需可见。
    pub fn save(&self) {
        let Some(path) = persist::app_support_path("settings.json") else {
            return;
        };
        persist::save_json(&path, self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_builtin_light() {
        let s = Settings::default();
        assert!(matches!(
            s.light_for(AgentStatus::Done),
            LightAnim::Ripple {
                color: Color::Green,
                ..
            }
        ));
        assert!(matches!(
            s.light_for(AgentStatus::Working),
            LightAnim::Ripple {
                color: Color::MutedGold,
                ..
            }
        ));
        assert!(matches!(
            s.light_for(AgentStatus::Offline),
            LightAnim::Steady {
                color: Color::Purple,
                ..
            }
        ));
    }

    #[test]
    fn done_notif_default_is_light_blue_fast_pulse() {
        // Done-Notification 默认 = 浅蓝、快速呼吸(与 DEV.md 一致)
        let st = StyleKey::DoneNotif.default_style();
        assert_eq!(st.color, Color::LightBlue);
        assert_eq!(st.anim, Anim::Pulse);
        assert_eq!(st.period_ms, 450);
    }

    #[test]
    fn missing_early_fields_fall_back_to_defaults() {
        // 回归:dot_size/styles 曾缺 serde(default),旧/残缺 settings.json 缺这两个 key
        // 时整体反序列化失败(其余自定义全丢)。现在逐字段回默认。
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.dot_size, DOT_SIZE_DEFAULT_PX);
        assert!(s.styles.is_empty());
        // styles 空 map → 逐键回内置默认,灯效不受影响。
        assert!(matches!(
            s.light_for(AgentStatus::Done),
            LightAnim::Ripple { .. }
        ));
    }

    #[test]
    fn click_through_defaults_true_and_roundtrips() {
        // 旧配置缺字段 → true(保持既有默认行为);序列化往返保住用户改的 false。
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert!(s.click_through);
        let s2 = Settings {
            click_through: false,
            ..Settings::default()
        };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s2).unwrap()).unwrap();
        assert!(!back.click_through);
    }

    #[test]
    fn show_light_defaults_true_and_roundtrips() {
        // 默认展示悬浮灯;旧配置缺字段 → true(保持既有默认行为);关掉后往返保住 false。
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert!(s.show_light);
        let s2 = Settings {
            show_light: false,
            ..Settings::default()
        };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s2).unwrap()).unwrap();
        assert!(!back.show_light);
    }

    #[test]
    fn override_changes_style() {
        let mut s = Settings::default();
        // 把 Done 改成红色常亮
        s.styles.insert(
            StyleKey::Done,
            StateStyle {
                color: Color::Red,
                anim: Anim::Steady,
                period_ms: 0,
                gradient_layers: GRADIENT_LAYERS_DEFAULT,
            },
        );
        assert!(matches!(
            s.light_for(AgentStatus::Done),
            LightAnim::Steady {
                color: Color::Red,
                ..
            }
        ));
    }

    #[test]
    fn override_done_notif_style() {
        // Done-Notification 也能改:这里改成绿色波纹
        let mut s = Settings::default();
        s.styles.insert(
            StyleKey::DoneNotif,
            StateStyle {
                color: Color::Green,
                anim: Anim::Ripple,
                period_ms: 1200,
                gradient_layers: GRADIENT_LAYERS_DEFAULT,
            },
        );
        let snap = Snapshot {
            sessions: vec![],
            global: AgentStatus::Done,
            done_notif: true,
            done_notif_ids: std::collections::HashSet::new(),
            recent_events: vec![],
        };
        assert!(matches!(
            s.light(&snap),
            LightAnim::Ripple {
                color: Color::Green,
                period_ms: 1200,
                ..
            }
        ));
    }

    #[test]
    fn missing_state_falls_back() {
        let mut s = Settings::default();
        s.styles.remove(&StyleKey::Error);
        assert!(matches!(
            s.light_for(AgentStatus::Error),
            LightAnim::Pulse {
                color: Color::Red,
                ..
            }
        ));
    }

    #[test]
    fn serialize_roundtrip() {
        let s = Settings::default();
        let text = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(back.dot_size, DOT_SIZE_DEFAULT_PX);
        assert_eq!(back.poll_interval_ms, 3000);
        assert!(back.hide_in_fullscreen); // 默认全屏自动隐藏浮窗
        assert_eq!(back.theme, Theme::FollowSystem); // 默认主题序列化往返
        assert_eq!(back.done_notif_duration_s, 30); // 默认持续时间往返
        assert!(back.styles.contains_key(&StyleKey::Done));
        assert!(back.styles.contains_key(&StyleKey::DoneNotif)); // 新增键也序列化
    }

    #[test]
    fn backward_compat_old_keys_deserialize() {
        // 旧配置文件只有 5 个状态键(无 done_notif),应能正常加载并回退默认。
        let old = r#"{"dot_size":20,"styles":{"done":{"color":"green","anim":"ripple","period_ms":1600},"working":{"color":"yellow","anim":"pulse","period_ms":1800}}}"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(s.dot_size, 20);
        assert_eq!(s.poll_interval_ms, 3000); // 旧配置无该字段 → 默认 3s
        assert_eq!(s.theme, Theme::FollowSystem); // 旧配置无 theme → 默认跟随系统
        assert_eq!(s.done_notif_duration_s, 30); // 旧配置无该字段 → 默认 30s
        assert!(matches!(
            s.light_for(AgentStatus::Done),
            LightAnim::Ripple { .. }
        ));
        // done_notif 缺失 → 默认浅蓝呼吸
        assert!(matches!(
            s.style_for(StyleKey::DoneNotif),
            StateStyle {
                color: Color::LightBlue,
                anim: Anim::Pulse,
                ..
            }
        ));
        // 旧 styles 子对象缺 gradient_layers → serde 默认 2(三层渐变)
        assert_eq!(s.style_for(StyleKey::Done).gradient_layers, 2);
    }

    #[test]
    fn period_clamped_to_minimum() {
        let mut s = Settings::default();
        s.styles.insert(
            StyleKey::Working,
            StateStyle {
                color: Color::Yellow,
                anim: Anim::Pulse,
                period_ms: 1,
                gradient_layers: GRADIENT_LAYERS_DEFAULT,
            },
        );
        assert!(
            matches!(s.light_for(AgentStatus::Working), LightAnim::Pulse { period_ms, .. } if period_ms >= 200)
        );
    }

    #[test]
    fn gradient_layers_clamped_and_default() {
        // 默认 = 2(三层渐变)
        assert_eq!(Settings::default().style_for(StyleKey::Done).layers(), 2);
        // 越界值(手改配置)经 StateStyle::layers() clamp 回 [0, 4]
        let mut s = Settings::default();
        s.styles.insert(
            StyleKey::Done,
            StateStyle {
                color: Color::Green,
                anim: Anim::Ripple,
                period_ms: 1600,
                gradient_layers: 99,
            },
        );
        assert_eq!(s.style_for(StyleKey::Done).layers(), GRADIENT_LAYERS_MAX);
    }

    #[test]
    fn old_blink_migrates_to_pulse() {
        // 旧配置文件里 Error/NeedsDeci 写的是 "blink";迁移后一律按 Pulse 解释,
        // 周期保留(Error 仍快、NeedsDeci 仍中速)。
        let old = r#"{"dot_size":16,"styles":{
            "error":{"color":"red","anim":"blink","period_ms":350},
            "needs_deci":{"color":"amber","anim":"blink","period_ms":1000}}}"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        assert!(matches!(
            s.light_for(AgentStatus::Error),
            LightAnim::Pulse {
                color: Color::Red,
                period_ms: 350,
                ..
            }
        ));
        assert!(matches!(
            s.light_for(AgentStatus::NeedsDeci),
            LightAnim::Pulse {
                color: Color::Amber,
                period_ms: 1000,
                ..
            }
        ));
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn light_position_optional_and_default() {
        // 无 light_pos 的旧配置 → None(启动用默认左上角)。
        let old = r#"{"dot_size":16,"styles":{}}"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(s.light_pos, None);
        // 默认也是 None。
        assert_eq!(Settings::default().light_pos, None);
        // 带 light_pos 能往返。
        let mut s = Settings::default();
        s.light_pos = Some(LightPosition {
            x: 100.0,
            y: 200.0,
            screen_id: 7,
        });
        let text = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(
            back.light_pos,
            Some(LightPosition {
                x: 100.0,
                y: 200.0,
                screen_id: 7
            })
        );
    }

    #[test]
    fn enabled_agents_default_and_roundtrip() {
        let s = Settings::default();
        assert_eq!(s.enabled_agents, AgentKind::IMPLEMENTED.to_vec());
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.enabled_agents, s.enabled_agents);
    }

    #[test]
    fn enabled_agents_backward_compat_absent() {
        // 旧配置无 enabled_agents → 默认全部(现有行为不变)
        let old = r#"{"dot_size":16,"styles":{}}"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(s.enabled_agents, AgentKind::IMPLEMENTED.to_vec());
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn enabled_agents_single_persists() {
        let mut s = Settings::default();
        s.enabled_agents = vec![AgentKind::OpenClaw];
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.enabled_agents, vec![AgentKind::OpenClaw]);
    }

    #[test]
    fn notify_on_default_roundtrip_and_backcompat() {
        // 默认 = [NeedsDeci, Error]
        let s = Settings::default();
        assert_eq!(
            s.notify_on,
            vec![AgentStatus::NeedsDeci, AgentStatus::Error]
        );
        // 往返
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.notify_on, s.notify_on);
        // 旧配置无此字段 → 默认
        let old = r#"{"dot_size":16,"styles":{}}"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(
            s.notify_on,
            vec![AgentStatus::NeedsDeci, AgentStatus::Error]
        );
    }

    #[test]
    fn load_rejects_corrupt_json_and_backs_up() {
        // 损坏的 settings.json → persist::load_or_default 备份 .bad + 回退默认。
        let dir = std::env::temp_dir().join(format!("asig_cfg_corrupt_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, "{ 这是损坏的 json").unwrap();
        let s = persist::load_or_default::<Settings>(&path);
        assert_eq!(s.dot_size, DOT_SIZE_DEFAULT_PX); // 回退默认
        assert!(dir.join("settings.json.bad").exists(), "应备份为 .bad");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hz_to_period_ms_rounds_and_clamps() {
        assert_eq!(Settings::hz_to_period_ms(2.0), 500);
        assert_eq!(Settings::hz_to_period_ms(0.5), 2000);
        assert!(Settings::hz_to_period_ms(1e9) >= 1); // 极高频不归零
    }

    #[test]
    fn set_anim_keeps_period_or_fills_default() {
        let mut st = StyleKey::Done.default_style();
        let p = st.period_ms;
        st.set_anim(Anim::Pulse); // 已有周期 → 不覆盖
        assert_eq!(st.period_ms, p);
        st.period_ms = 0;
        st.set_anim(Anim::Ripple); // 0 周期切动态 → 补默认
        assert_eq!(st.period_ms, DEFAULT_PERIOD_MS);
        st.period_ms = 0;
        st.set_anim(Anim::Steady); // 切常亮 → 不补
        assert_eq!(st.period_ms, 0);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn reset_style_restores_default_and_done_notif_duration() {
        let mut s = Settings::default();
        s.styles.insert(
            StyleKey::Done,
            StateStyle {
                color: Color::Red,
                anim: Anim::Steady,
                period_ms: 0,
                gradient_layers: GRADIENT_LAYERS_DEFAULT,
            },
        );
        s.reset_style(StyleKey::Done);
        assert_eq!(s.style_for(StyleKey::Done), StyleKey::Done.default_style());
        s.done_notif_duration_s = 12;
        s.reset_style(StyleKey::DoneNotif); // 连带持续时间
        assert_eq!(s.done_notif_duration_s, DONE_NOTIF_DURATION_DEFAULT_S);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn reset_general_fields_is_partial() {
        let mut s = Settings::default();
        s.dot_size = 60;
        s.poll_interval_ms = 5000;
        s.theme = Theme::Dark;
        s.enabled_agents = vec![];
        s.notify_on = vec![];
        s.hide_in_fullscreen = false;
        s.lang = Lang::En; // 非本页字段,应保持
        s.done_notif_duration_s = 10;
        s.reset_general_fields();
        assert_eq!(s.dot_size, DOT_SIZE_DEFAULT_PX);
        assert_eq!(s.poll_interval_ms, default_poll_interval_ms());
        assert_eq!(s.theme, Theme::FollowSystem);
        assert_eq!(s.enabled_agents, AgentKind::IMPLEMENTED.to_vec());
        assert_eq!(s.notify_on, default_notify_on());
        assert!(s.hide_in_fullscreen);
        assert_eq!(s.lang, Lang::En); // 未动
        assert_eq!(s.done_notif_duration_s, 10); // 未动
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn normalize_clamps_numeric_fields() {
        // 手改 settings.json 绕过 UI clamp 的值,load 后被 clamp 回合法范围。
        let mut s = Settings::default();
        s.dot_size = 5; // < DOT_SIZE_MIN_PX(20)
        s.done_notif_duration_s = 1; // < MIN_S(5)
        s.poll_interval_ms = 10; // < 1000ms 下限
        s.normalize();
        assert_eq!(s.dot_size, DOT_SIZE_MIN_PX);
        assert_eq!(s.done_notif_duration_s, DONE_NOTIF_DURATION_MIN_S);
        assert_eq!(s.poll_interval_ms, 1000);
        // 已合法的值不动
        s.dot_size = 50;
        s.poll_interval_ms = 3000;
        s.normalize();
        assert_eq!(s.dot_size, 50);
        assert_eq!(s.poll_interval_ms, 3000);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn normalize_filters_unimplemented_agents() {
        // 老配置/手改写入未实现的 CodeBuddy/Trae → normalize 过滤掉,避免静默不监控。
        let mut s = Settings::default();
        s.enabled_agents = vec![AgentKind::Claude, AgentKind::CodeBuddy, AgentKind::Trae];
        s.schema_version = 3; // 隔离 Zcode/WorkBuddy 迁移,专测 retain(未实现 kind 被滤掉)
        s.normalize();
        assert_eq!(s.enabled_agents, vec![AgentKind::Claude]);
        // 全是未实现 → 空(允许全不选 = 不监控任何 agent)
        s.enabled_agents = vec![AgentKind::CodeBuddy];
        s.schema_version = 3; // 隔离 Zcode/WorkBuddy 迁移,专测 retain(未实现 kind 被滤掉)
        s.normalize();
        assert!(s.enabled_agents.is_empty());
    }

    #[test]
    fn schema_version_default_is_one_and_roundtrip() {
        let s = Settings::default();
        assert_eq!(s.schema_version, 1);
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.schema_version, 1);
        // 老配置缺该字段 → 默认 1
        let old = r#"{"dot_size":16,"styles":{}}"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(s.schema_version, 1);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn zcode_migration_appends_for_v1_configs() {
        // v1 老配置(三 agent,无 Zcode)→ normalize 补 Zcode + 升到当前版本(连带补 WorkBuddy)。
        let mut s = Settings::default();
        s.enabled_agents = vec![AgentKind::Claude, AgentKind::OpenClaw, AgentKind::Hermes];
        s.schema_version = 1;
        s.normalize();
        assert_eq!(
            s.enabled_agents,
            vec![
                AgentKind::Claude,
                AgentKind::OpenClaw,
                AgentKind::Hermes,
                AgentKind::Zcode,
                AgentKind::WorkBuddy
            ]
        );
        assert_eq!(s.schema_version, 3);
        // 二次 normalize 幂等(不重复 append)。
        s.normalize();
        assert_eq!(
            s.enabled_agents
                .iter()
                .filter(|k| **k == AgentKind::Zcode)
                .count(),
            1
        );
        // 当前版本的配置里用户已手动关掉 Zcode / WorkBuddy → 不再自动加回。
        let mut s2 = Settings::default();
        s2.enabled_agents = vec![AgentKind::Claude];
        s2.schema_version = 3;
        s2.normalize();
        assert_eq!(s2.enabled_agents, vec![AgentKind::Claude]);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn workbuddy_migration_appends_for_v2_configs() {
        // v2 配置(已有 Zcode 开关,用户手动关了它)→ 只补新增的 WorkBuddy,不把 Zcode 加回。
        let mut s = Settings::default();
        s.enabled_agents = vec![AgentKind::Claude, AgentKind::OpenClaw, AgentKind::Hermes];
        s.schema_version = 2;
        s.normalize();
        assert_eq!(
            s.enabled_agents,
            vec![
                AgentKind::Claude,
                AgentKind::OpenClaw,
                AgentKind::Hermes,
                AgentKind::WorkBuddy
            ]
        );
        assert_eq!(s.schema_version, 3);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn agent_kinds_roundtrip_through_serde() {
        // 每个 variant 的 snake_case 名都能往返(新 agent 的配置值写坏会让整个 settings.json 解析失败)。
        for (kind, name) in [
            (AgentKind::Claude, "claude"),
            (AgentKind::CodeBuddy, "code_buddy"),
            (AgentKind::OpenClaw, "open_claw"),
            (AgentKind::Hermes, "hermes"),
            (AgentKind::Zcode, "zcode"),
            (AgentKind::WorkBuddy, "work_buddy"),
            (AgentKind::Trae, "trae"),
        ] {
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(json, format!("\"{name}\""));
            assert_eq!(serde_json::from_str::<AgentKind>(&json).unwrap(), kind);
        }
    }
}
