# Asig

[![CI](https://github.com/kokifish/Asig/actions/workflows/ci.yml/badge.svg)](https://github.com/kokifish/Asig/actions/workflows/ci.yml)
[![CodeQL](https://github.com/kokifish/Asig/actions/workflows/codeql.yml/badge.svg)](https://github.com/kokifish/Asig/security/code-scanning)
[![Release](https://img.shields.io/github/v/release/kokifish/Asig)](https://github.com/kokifish/Asig/releases/latest)

macOS 上的多 Agent 状态监控灯。把 Claude Code / OpenClaw / Hermes / Zcode / WorkBuddy 的实时状态,变成屏幕上一眼就懂的灯。

**三种形态**:菜单栏状态灯 + 全局置顶的动态药丸浮窗 + 点灯弹出详情(各 agent 会话列表 + 最近开始/完成事件)/设置面板。
**目标**:切到别的窗口干活,瞄一眼就知道 —— 在跑 / 完成了 / 要你决策 / 出错了。

> 当前为早期版本(Phase 1–2)。Claude Code / OpenClaw / Hermes / Zcode / WorkBuddy 已支持;CodeBuddy / Trae 暂不支持。

______________________________________________________________________

## 灯的含义

| 优先级 |         灯         | 状态      | 动画 | 含义                              |
| :----: | :----------------: | --------- | ---- | --------------------------------- |
|   5    |       🔴 红        | Error     | 快闪 | 报错且无法自动恢复                |
|   4    |      🟠 琥珀       | NeedsDeci | 慢闪 | 待决策(要权限 / 要输入)           |
|   3    |       🟣 紫        | Offline   | 常亮 | 不可观测 / 卡住 / 进程没了 / 未知 |
|   2    | 🟡 金黄(MutedGold) | Working   | 波纹 | 正在跑                            |
|   1    |       🟢 绿        | Done      | 波纹 | 完成 / 空闲 / 初始默认态          |

- **Done Notification**:别的状态刚转入 Done 时,灯短暂变成**浅蓝、快速呼吸**(菜单栏用 🔵 表示),提示「刚完成,回来看」;窗口时长可在设置调整,之后回退为绿色波纹。
- 多个会话同时存在时,灯显示最需要关注的那一个(优先级数字大者覆盖:**红 > 琥珀 > 紫 > 金黄 > 绿**)。
- `NeedsDeci` / `Error` / `Offline` 一旦出现即**保持**,只有重新 `Working` 或 `Done` 才解除——不会因超时自动变。

## 动效说明

灯的颜色之外,还有 3 种动效(括号内为通用英文 / 代码里的名字):

| 动效 | 英文             | 看起来                           |
| ---- | ---------------- | -------------------------------- |
| 常亮 | Steady(solid)    | 纯色不变                         |
| 呼吸 | Pulse(breathing) | 明暗往复(周期越短越「闪」)       |
| 波纹 | Ripple(sonar)    | 一圈环以圆点为圆心对称扩散并淡出 |

- **快闪 / 慢闪 / 呼吸都是 `Pulse`**,只是周期不同(Error 最快 → NeedsDeci → Working)。
- 药丸浮窗默认停在主屏左上角;拖到任意位置(含外接屏)都会记住,下次启动自动回到上次位置。
- 每个状态的动效、颜色、快慢都能在**设置**里单独调,即时生效、自动保存。

## 安装与运行

需要 macOS + Rust 工具链。

```bash
git clone https://github.com/kokifish/Asig.git
cd Asig
cargo run -p agent-light            # 直接跑(debug)
# 或构建发布版(更小、更省):
cargo build --release -p agent-light
./target/release/agent-light
```

打包成正式 `.app`(菜单栏 accessory,不占 Dock,可拖进 `/Applications`):

```bash
./scripts/make-app.sh               # 产物: build/Asig.app
open build/Asig.app                 # 运行测试
cp -R build/Asig.app /Applications/ # 安装
```

一键安装(零成本,免手动编译/打包;无 Release 时自动从源码构建):

```bash
curl -fsSL https://raw.githubusercontent.com/kokifish/Asig/main/scripts/install.sh | bash
```

> 国内网络拉依赖慢,可配 rsproxy 镜像(见 DEV.md「依赖镜像」)。

启动后:右上角菜单栏出现灯;屏幕上方出现一个药丸浮窗。**零配置**,自动发现已安装的 agent 会话。

## 退出

点菜单栏灯 → 弹出面板 → **退出**。

## 支持的 Agent

| Agent       | 支持        | 怎么读状态                                                                                                                                         |
| ----------- | ----------- | -------------------------------------------------------------------------------------------------------------------------------------------------- |
| Claude Code | ✅          | `~/.claude/sessions/<pid>.json`(`busy`/`idle`/`shell`/`waiting`) + transcript 尾部信号(`waiting` 或 `busy`+`end_turn`→🟠)                          |
| CodeBuddy   | ⏳ 暂不支持 | (实现已保留,待恢复;见 DEV.md)                                                                                                                      |
| OpenClaw    | ✅          | `~/.openclaw/state/openclaw.sqlite`(按 agent 聚合 task/flow/subagent runs)                                                                         |
| Hermes      | ✅          | `~/.hermes/state.db`(cli/tui 会话 messages 尾部 `tool_calls`/`stop` 信号)+ `gateway_state.json`(gateway 存活 / `active_agents`)                    |
| Zcode       | ✅          | `~/.zcode/cli/db/db.sqlite`(尾部 message `role`/`completed`/`error` + part `step-finish.reason`/`tool.state.status`;pending 停留 >10s → 🟠 等授权) |
| WorkBuddy   | ✅          | `~/.workbuddy/workbuddy.db`(`sessions.status`:working / planning → 🟡,pending → 🟠,failed / error → 🔴)+ `sessions/<pid>.json`(宿主存活)           |
| Trae        | ⏳ 暂未     | (闭源,需 Accessibility,见 DEV.md)                                                                                                                  |

WorkBuddy 与 Zcode 同粒度:同一项目目录下的多个会话聚合成一行,显示项目名;未打开文件夹的会话显示会话标题。

## 隐私

纯本地:只读取上述 agent 在你电脑上自己写的状态文件,不联网、不上传任何数据。

## 已知限制

- 药丸浮窗默认点击穿透;想用鼠标拖动浮窗,可在 **Drop-down 的「锁定」** 或 **设置 → 浮窗点击穿透** 任一处取消勾选(两处同步同一开关)。
- 不想展示悬浮灯时,可在 **Drop-down 的「悬浮灯」** 取消勾选(默认勾选;取消后仅保留菜单栏灯,重启后仍记住选择)。
- 🟣(异常 / 不可观测):所有会话都消失时自然出现;另外 **Asig 见过的 Claude 进程若崩溃/被杀**(残留 session 文件)也会标 🟣。🟠(需决策)Claude Code 已支持:`status=waiting` 或 `busy`+transcript 尾部 `end_turn`→🟠(`tool_use`/`user`→🟡),无需 hook;🔴(报错)Claude Code 状态文件不提供,仍需 hook 精准触发(详见 DEV.md)。
- OpenClaw:`flow_runs.status='blocked'` → 🟠 待决策(可能含投递卡住等非「等用户输入」情形,准度待 trajectory 解析补强)。
- WorkBuddy:🟠 来自 WorkBuddy 自己记录的会话状态 `pending`(等输入 / 等授权 / 回答提问,不细分);WorkBuddy 未运行时不显示任何会话。事件列表的内容是会话标题(WorkBuddy 的消息正文不在状态库里),在跑很久的任务也不会因超时被判成完成。
- 设置面板(菜单栏灯 → 设置…):浮窗外观(大小/颜色/动画/速度)、轮询间隔、主题、完成通知、开机自启动等均可配;界面随系统无障碍开关自适应。改动即时生效并持久化到 `~/Library/Application Support/Asig/settings.json`。

更多信息与灯效精确参数(色值 / 周期 / 窗口时长默认值)见 [DEV.md](./DEV.md)。
