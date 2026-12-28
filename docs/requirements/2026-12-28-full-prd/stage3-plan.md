# Stage 3 实施计划：深度协作、定时自动化与全屋跳板扩展

> **关联文档**：[全量 PRD](./full-prd.md) · [系统架构](../../architecture/system-architecture.md) · [开发规范](../../dev/dev-guide.md)  
> **前置阶段**：[Stage 2：影音获取闭环与站内通知中心](./stage2-plan.md)

---

## 1. 阶段定位、前置依赖与需求映射

- **目标**：补全 `OpenMausBot` 最具灵魂的 **群聊智能路由 + 异步跨 Bot 协作派单树 + 崩溃防重放**，以及 **Cron 定时巡检告警、可选后台记忆提炼（含群聊防幻觉）、通用出站通知、便携 `.md` 团队导入导出**，并按需激活 **家庭局域网全屋跳板子模块**（使 TS-428 升级为“7×24 常驻接单 → 按需唤醒家里强算力设备 → 动态挂载远程 MCP 干重活”的 Home AI Control Plane）。
- **前置依赖**：Stage 2 已完成（具备站内通知中心、`media_jobs`、`assignments` 基础表与 `vault.bin`）；`FR-10` 全屋跳板子模块按实际家庭网络设备接入需求开启。
- **本阶段覆盖需求**：

| 需求编号 | 内容摘要 | 关键边界 |
| :--- | :--- | :--- |
| `FR-03.3` | `Auto Room Router`（轻量模型 1.5s 自动挑选专员） | 超时、无 Key 或置信度 `< 0.6` 时 Fail-open 无感回退主管 |
| `FR-03.4` | 跨 Bot 异步派单任务树（`coordinate_bots`：`work`/`consult`/`notify`） | 深度/循环祖先校验；父任务 `waiting` 释放内存，子完成经 `inbox` 唤醒 |
| `FR-03.5`（完整） | 完整 `open()` 崩溃对账与 `outward` 外部写副作用防重放 | 模拟重启绝不重复执行已 `transmission_add` 的中断轮次 |
| `FR-04.7` | 可选后台记忆提炼（Capture）与夜间整理（Tidy） | 默认关闭；群聊仅采信主人原话（校验原文 `quote`）与已验证结果，强制过 `scan_threat` |
| `FR-06.4` | NAS 阈值定时巡检与主动站内告警 | 同类告警带冷却防刷屏窗口 |
| `FR-09.3~9.4` | Cron / 间隔定时任务（Routine）管理；可选浏览器 Web Push 与通用出站 Webhook | 上一次未跑完自动跳过本次；绝不内置绑定第三方商业 IM SDK |
| PRD §2.2 | 便携 `.md` 团队模板导入 / 导出 | 导出绝不含聊天记录、记忆与密钥；导入的定时任务默认暂停 |
| `FR-10.1`（按需） | 受控设备台账（`device_registry`：别名、IP、MAC、SSH 端口、`cred://` 句柄、MCP URL） | 未登记设备默认硬拦截，防内网 SSRF |
| `FR-10.2`（按需） | 局域网 WOL 远程唤醒与端口上线探测 | 严格校验 MAC 地址格式与局域网广播地址 |
| `FR-10.3`（按需） | 内置纯 Rust `russh` 受控运维（只读白名单免批、变更命令弹审批卡） | 强超时保护，不调用 QTS 老旧系统 `ssh` |
| `FR-10.4`（按需） | 局域网 HTTP / 智能家居受控调用与 `rmcp` Remote MCP 动态挂载 | 远端离线时优雅降级，绝不拖垮 NAS 核心运行 |

---

## 2. 数据层与持久化增量（Schema v3）

- **`core.db` 新增 / 启用**：
  - `assignment_events` 与 `inbox` 全面启用（Partial Index：`idx_inbox_pending`）；
  - `routines`（`id, name, bot_id, schedule_kind ('cron'|'interval'), expr, prompt, enabled, last_run_at, last_status, next_run_at`）；
  - `routine_runs`（`id, routine_id, assignment_id, started_at, finished_at, status, summary`）；
  - `outbound_channels`（`id, kind ('web_push'|'webhook'), endpoint, secret_ref, enabled`）；
  - `alert_cooldowns`（`alert_key PRIMARY KEY, last_sent_at`）；
  - `device_registry` 扩展字段：`kind ('pc'|'mac'|'router'|'ha'|'linux')`、`readonly_patterns_json`（只读命令正则白名单）、`probe_port`、`last_seen_at`、`notes`。
- **记忆元数据与 Vault 扩展**：
  - `bot` 配置新增 `auto_upkeep_enabled`（默认 `false`）与 `room_capture_enabled`（默认 `false`）。
  - `vault.bin` 支持存储设备 SSH 私钥（Ed25519 / RSA）、智能家居 Bearer Token 及 Remote MCP 请求头，统一经 `cred://device/<alias>` 引用。

---

## 3. 后端模块与核心接口增量

### 3.1 深度协作与自动化（必选核心）
- **新增依赖**：`croner = "2"`（纯 Rust Cron 表达式解析；可选按需启用 `zeroclaw-a2a` 协议接口）。
- `src/orchestrator/decider.rs`：`Auto Room Router`（`temperature: 0` + 严格 JSON Schema，硬超时 `1500ms`，Fail-open 回退）。
- `src/orchestrator/runtime.rs`：启用 `waiting -> inbox -> resume` 完整父子任务树、循环祖先与深度上限检查（`max_depth = 3`）、级联取消、以及完整 `open()` 外部副作用防重放。
- `src/tools/builtin.rs`：新增 `coordinate_bots` 与 `trigger`（管理 Routine）。
- `src/orchestrator/routines.rs`：调度器（每 30s 检查内存到期任务，无任务零触盘；跳过重叠运行；联动 `nas_health` 阈值检测写入站内通知中心与冷却表）。
- `src/orchestrator/upkeep.rs`：可选空闲 Capture 与夜间 Tidy（严格校验 `quote`、防同伴幻觉传染、走 `ScannedMemory` 与 `memory-journal` 可回滚）。
- `src/orchestrator/notify_out.rs`：通用出站 Webhook（HMAC 签名）与可选 Web Push。
- `src/orchestrator/team_pkg.rs`：YAML frontmatter + Markdown 便携团队包导入/导出器（显式剔除聊天/记忆/凭据）。
- **新增 REST 端点**：
  - `GET/POST/PATCH/DELETE /api/routines`、`POST /api/routines/{id}/run-now`、`GET /api/routines/{id}/runs`
  - `GET/POST /api/teams/export` & `/api/teams/import`（含预览确认）
  - `GET/POST/DELETE /api/settings/outbound`（通用出站通知 / Web Push 订阅）

### 3.2 家庭局域网全屋跳板子模块（`src/tools/bastion/`，按需启用）
- **新增依赖（纯 Rust，禁 OpenSSL）**：`russh = "0.49"` + `russh-keys = "0.49"`、`rmcp`（仅开 `client` + `transport-streamable-http-client`）；WOL 使用原生 `tokio::net::UdpSocket`（102 字节 Magic Packet，零额外依赖）。
- `wol.rs`：`lan_wol_wake`（发送魔术包至 `255.255.255.255:9`，可选轮询 `probe_port` 确认上线）。
- `ssh.rs`：`lan_ssh_exec`（从 Vault 临时解封私钥、`zeroize` 擦除、支持超时强杀与输出截断脱敏；命中 `readonly_patterns_json` 视为 `ReadOnly`，其余在 `Ask` 或高危匹配时强制走 `ApprovalBroker` 弹卡）。
- `http_bridge.rs`：`lan_http_call`（严格限定只访问 `device_registry` 已登记 IP 与端口，防 SSRF）。
- `remote_mcp.rs`：通过 `rmcp` Streamable HTTP Client 动态拉取在线电脑暴露的远程工具清单，带统一前缀与失效降级挂载至 **小维 / 小智**，并通过 `find_tool` / `use_tool` 摘要桥接避免撑爆小模型窗口。
- **新增 REST 端点**：`GET/POST/PATCH/DELETE /api/devices`、`POST /api/devices/{id}/wake`、`POST /api/devices/{id}/probe`、`POST /api/devices/{id}/mcp-refresh`。

---

## 4. 前端 UI 增量（`web/`）

- **`RoutinesView.tsx`**：定时任务列表、Cron/间隔编辑器、暂停/启用/立即运行与执行历史。
- **群聊协作卡片**：对话流内展示 `coordinate_bots` 子任务折叠树与状态标签（`waiting` / `running` / `settled`），以及 `Picked by Auto · 92%` 轻量路由标注。
- **团队导入导出向导**：选择部门/角色一键导出 `.md`，导入前展示安全预览（确认无密钥、所有定时任务默认暂停）。
- **记忆设置开关**：在 `BotPanel` 中增加默认关闭的「后台自动提炼 / 群聊学习」开关。
- **`DevicesView.tsx`（按需）**：设备台账管理页（在线状态徽章、一键唤醒按钮、SSH 密钥/Token 只写配置、只读命令白名单与 Remote MCP 连接探测/工具列表预览）。

---

## 5. 实施任务拆解

- **Part A（协作与自动化）**：
  1. 落地 Schema v3 迁移（`routines`、`routine_runs`、`outbound_channels`、`alert_cooldowns`、`device_registry` 扩展）。
  2. 实现 `decider.rs`（1.5s 超时 Fail-open）并接入 `router.rs`。
  3. 升级 `runtime.rs` 支持完整 `Assignment` 派单树、`inbox` 唤醒、循环拦截与 `outward` 重启防重放，注册 `coordinate_bots`。
  4. 实现 `routines.rs` 调度器、防重叠跳过、NAS 阈值告警冷却与通用出站通知 `notify_out.rs`。
  5. 实现默认关闭的 `upkeep.rs`（带原文 `quote` 校验与防投毒）与 `team_pkg.rs` 导入导出。
  6. 完成前端 `RoutinesView.tsx`、协作子任务卡、团队导入导出向导及记忆开关。
- **Part B（全屋跳板子模块，按家庭设备接入需求启动）**：
  7. 支持 `vault.bin` 存 SSH 私钥，实现 `wol.rs` 与 TCP 端口上线探测。
  8. 实现 `ssh.rs`（纯 Rust `russh` + 只读正则判定 + 超时强杀 + 输出脱敏）、`http_bridge.rs`（防 SSRF）与 `remote_mcp.rs`（`rmcp` 动态拉取与离线降级）。
  9. 实现 `/api/devices/*` 接口与前端 `DevicesView.tsx`，并验证 `aarch64-unknown-linux-musl` 静态编译无 C/OpenSSL 依赖渗入。

---

## 6. 测试与验收门禁

- **调度与防重放测试**：Mock 超时/500 错误验证 `Auto Room Router` 1.5s 内无感回退主管；制造 A→B→A 派单验证循环拦截；模拟在 `transmission_add` 写入 `outward` 后强杀进程并重启，验证 `open()` 将其标为 `failed` 且绝不重跑。
- **防幻觉与隐私测试**：验证开启 `room_capture` 后同伴 Bot 未经验证的猜测绝不会写入记忆；验证导出的 `.md` 团队模板中 `0` 处凭据、`0` 条记忆或对话正文。
- **跳板安全与降级测试（启用 Part B 时）**：尝试向未登记内网 IP 或 `169.254.169.254` 发起 `lan_http_call` / `lan_ssh_exec` 验证硬拦截并返回 `403` + 记录审计；SSH 私钥绝不出现在日志或工具返回中；WOL 唤醒 → `lan_ssh_exec` 只读免批/写命令弹审批卡 → Remote MCP 调用与离线优雅降级。
- **构建与真机门禁**：`cargo test`、`cargo build --release --target aarch64-unknown-linux-musl`（通过静态断言）、`pnpm --dir web build` 全绿；TS-428 上实测定时任务空载运行不干扰机械盘休眠，内存峰值 **`<= 75 MB RSS`**。
