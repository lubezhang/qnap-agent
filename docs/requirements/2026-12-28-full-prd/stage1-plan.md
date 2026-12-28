# Stage 1 实施计划：MVP 核心闭环（底座、记忆安全与 NAS 管家）

> **关联文档**：[全量 PRD](./full-prd.md) · [系统架构](../../architecture/system-architecture.md) · [开发规范](../../dev/dev-guide.md)  
> **下一阶段**：[Stage 2：影音获取闭环与站内通知中心](./stage2-plan.md)

---

## 1. 阶段定位、前置依赖与需求映射

- **目标**：从零搭建可通过 GitHub Actions 产出 `aarch64-unknown-linux-musl` 静态 `.qpkg` 的工程骨架，一次性交付 **可上线日常使用的完整 MVP（`v0.1.0-mvp`）**——涵盖 **配对鉴权与多模型流式单聊、混合四层透明 Markdown 记忆、`Full Access + Undo` 安全治理框架、多角色群聊室（`@` 并行与消歧）以及三大预置角色（🧭 小智 / 🛠️ 小维 / 📂 小知）**。
- **前置依赖**：无（首阶段，独立闭环）。
- **本阶段覆盖需求**：

| 需求编号 | 内容摘要 | 关键边界 |
| :--- | :--- | :--- |
| `FR-01.1` | 首次启动打印随机配对码并初始化管理员密码 | 配对码验证后立即作废；未初始化前拦截业务 API |
| `FR-01.2` | HttpOnly SameSite Cookie + Bearer 双鉴权与防爆破冷却 | 返回 `401`/`429`，日志绝不打印密码或完整 Token |
| `FR-01.3` | 多模型 Provider 配置（OpenAI-Compat / Anthropic）与一键探测 | API Key 只写不回显（前端仅显示 `已配置`） |
| `FR-01.4` | 白名单共享目录管理与按 Bot 分配子集 | 拒绝挂载 `/`、`/etc`、`/tmp` 及 Agent 自身 `data/` 目录 |
| `FR-01.5` | Midnight / Daylight 双主题与低压保护预警（`MemAvailable < 220 MB`） | 低压时拒绝新建非紧急并发轮次（`503`） |
| `FR-02.1~2.5` | 三栏响应式 Web/PWA、线程管理、流式 Markdown/思考折叠、`steer` 与中止、幂等与 SSE 断线补帧 | 移动端 `< 768px` 折叠抽屉；`Last-Event-ID` 2000 条环形重放 |
| `FR-03.1~3.2` | 群聊室创建/成员编排、`@` 并行点名、`Lead` 兜底与重名消歧提问卡 | 至少 1 名成员且主管在列表内；禁止猜测模糊 `@` 身份 |
| `FR-03.5`（基础） | 启动对账检查（恢复挂起卡 + 中断轮次提示，为 Stage 3 完整任务树打底） | 避免重启后消息卡死 |
| `FR-04.1~4.2` | 全局 `ABOUT_ME.md`（4 KB）与 `forget` 防复学黑名单；家庭共享 `TEAM.md`（6 KB） | 全员只读注入；删除后防其他 Bot 再次学回 |
| `FR-04.3` | 角色 `MEMORY.md`（200 行 / 24 KB 硬上限）与滚动归档 `memory/archive.md` | 先原子写 `archive.md` 再换 `MEMORY.md`；无日期手写行永不淘汰 |
| `FR-04.4` | 单会话独立笔记 `threads/<id>.md`（100 行 / 12 KB）与 48h `Recent-work brief`（限 10 行） | 仅 1:1 非主线程加载会话笔记 |
| `FR-04.5` | 零词典 CJK Bigram FTS5 自动召回与 `memory_grants` 跨 Bot 分类只读授权 | 零本地向量内存开销；注入用户消息前不破坏 `systemStable` |
| `FR-04.6` | 右侧记忆进度条、在线编辑（`expectedHash` `409` 冲突保留草稿）、手动一键整理与日记 Undo | `memory-journal/` 位于工作区外，防 Bot 篡改 |
| `FR-05.1~5.5` | 默认 `Full Access + Undo`、全局撤销抽屉、按 Bot/线程切换 `Ask`、物理删除强制弹卡、提问卡、`Safety Floor` 与 `cap-std` 句柄沙箱 | 审批卡 15m 超时自动拒接；`InfoOnly` 上下文禁调写/删工具 |
| `FR-05.6~5.7` | `vault.bin`（`ChaCha20-Poly1305`）加密存储、输出脱敏、来源防伪打标与哈希链 `audit_log` | 禁触 `/tmp` 与 `vault.bin`；外部文本强制 `information only` |
| `FR-06.1~6.3` | 🛠️ 小维：CPU/负载/内存/卷容量、硬盘温度与 SMART、`/etc/config/qpkg.conf` 自动发现 | QTS 命令缺失平滑降级 `unavailable`；自动隐藏配置中的凭据字段 |
| `FR-07.1~7.4` | 📂 小知：目录检索（屏蔽噪音目录）、64 KB 脱敏预览、可逆批量重命名归档、重复文件报告、审批删 | 经 `cap-std` `O_NOFOLLOW`；禁止静默跨挂载点拷贝；**重复文件仅报告不自动删**；`fs_delete` 强制弹卡 |

- **明确不在本阶段**：影音闭环与站内通知中心（Stage 2）、`Auto Room Router` / 完整异步派单树 / 定时巡检告警 / 后台自动 Capture & Tidy / 家庭局域网跳板（Stage 3）。

---

## 2. 数据层与持久化设计（Schema v1）

所有文件锚定 `${DATA_DIR}/`（`0700` 目录，`0600` 文件），统一 `WAL` + `cache_size = -4096` + `journal_size_limit = 16777216` + `wal_autocheckpoint = 0`（专用 DB Actor 线程 + `dirty: AtomicBool` + 60s `PASSIVE` checkpoint，空载零触盘以保护机械盘休眠）：

- **`core.db`**：
  - 基础鉴权与配置：`schema_migrations`、`admin_auth`、`auth_sessions`、`providers`、`settings`（存全局白名单根目录 `allowed_roots_json`）。
  - 团队与群聊：`bots`（预置 **🧭 小智**、**🛠️ 小维**、**📂 小知**，物理隔离 `allowed_tools_json`、`allowed_roots_json`、`approval_mode`、`memory_grants_json`）、`rooms` & `room_members`（预置 `#家庭中枢`，主管小智，`routing_mode = 'lead'`）。
  - 执行与审计：`threads`、`assignments`（支持 `queued/running/needs_input/completed/failed/cancelled` 与 `question_json` / `evidence_json` 含 `outward[]`）、`audit_log`（SHA-256 哈希链）、`undo_ledger`（支持 `memory_edit`、`bot_patch` 与 `fs_move` `{ src, dst, inode, size }`）。
  - 预留空表：`device_registry`（Stage 3 启用）。
- **`messages.db`**：
  - `messages`（`(thread_id, id)` 主键 + `idx_messages_thread_at`，支持正文、`activity` / `approval` / `question` / `undo` 类型及未决卡片 Partial Index）。
  - `messages_fts`（`FTS5` 虚拟表：`thread_id UNINDEXED, msg_id UNINDEXED, bot_id UNINDEXED, cjk_text`）。
  - `command_receipts`（`send_id` 幂等去重）。
- **加密、记忆与轨迹文件**（全部位于 `${DATA_DIR}/` 下）：
  - `vault.bin`（`ChaCha20-Poly1305` + `zeroize`）、`events/<thread_id>.ndjson`（落盘前脱敏轮转）、`prompt-split/<hash>.json`、`logs/`、`tmp/`。
  - `shared_memory/{ABOUT_ME.md, TEAM.md, forget-blocklist.json}`。
  - `workspaces/<bot_id>/{SOUL.md, MEMORY.md, memory/{archive.md, threads/, log/}}`。
  - `memory-journal/<bot_id>.ndjson`（位于工作区外，记录 `beforeHash`/`afterHash`/`beforeText`/`redacted`）。

---

## 3. 后端模块与核心接口设计

### 3.1 工程骨架与 `ZeroClaw` 反腐层
- `Cargo.toml`（`edition = "2024"`、`rust-version = "1.96.0"`，仅引入 `zeroclaw-{providers, memory, security, runtime}` 最小特性，强制 `rustls + ring` 禁 `openssl-sys`）。
- `src/main.rs`（`worker_threads(2)`、优雅 `SIGTERM` 排空）、`src/config.rs`（拒绝 `/tmp`）、`src/contracts.rs`。
- `src/adapters/llm.rs`（`LlmGateway` Trait：流式输出 + `probe`）。
- `src/adapters/memory.rs`（`MemoryEngine` Trait，组合 `zeroclaw-memory` 的 `ScannedMemory` + `AgentScopedMarkdownMemory` + `SqliteMemory` `NoopEmbedding` 装饰链）。
- `src/adapters/security.rs`（`SandboxVault` Trait：加解密、`cred://` 解析、`redact_text`、`cap-std` `O_NOFOLLOW` `open_scoped_dir()`）。
- `src/adapters/channel.rs`（预留 `ChannelAdapter` Trait）。

### 3.2 编排层与安全 5 步流水线
- `src/orchestrator/bus.rs`（50ms `content.delta` 合并、有界队列、2000 条环形重放缓冲、脱敏 NDJSON）。
- `src/orchestrator/prompt_split.rs`（`systemStable` / `systemVolatile` SHA-256 指纹切分）。
- `src/orchestrator/provenance.rs`（`[From <who> · <what> · <authority>]` 与同形字转义）。
- `src/orchestrator/pressure.rs`（每 5s 读 `/proc/meminfo` 与 `/proc/loadavg`）。
- `src/orchestrator/memory_layers.rs`（四层加载与预算控制、先归档后替换原子写、零词典 CJK Bigram 分词、48h 简报生成、单轮召回上限 4 笔记 + 4 对话 + 2 归档 `<= 6000` 字符、手动一键整理与 `memory-journal`）。
- `src/orchestrator/safety_floor.rs`（硬禁写 `/etc/config/*`、禁触 `/` 与 `/tmp`、禁读 `vault.bin` 与 `memory-journal/`、基础防 SSRF）。
- `src/orchestrator/broker.rs`（`ApprovalBroker`：`DashMap<req_id, oneshot::Sender>` 一次消费、15m 超时、随 Turn 中止级联关闭；物理删除强制弹卡、`Ask` 写操作弹卡）。
- `src/orchestrator/undo.rs`（`UndoLedger` 登记与回滚：`memory_edit`、`bot_patch` 与基于 `inode`/`size` 校验的 `fs_move`）。
- `src/orchestrator/router.rs`（群聊 `@<name>` 精确匹配多角色并行派发、受 `Semaphore(3)` 约束；同名/未命中触发 `ask_user` 消歧；无 `@` 按 `lead` / `mention_only` 处理）。
- `src/orchestrator/runtime.rs`（`tick()` 准入、`Semaphore(3)`、运行中 `asides[]` 插话、中止、`NO_PROGRESS_STRIKES = 2` / `SAME_ERROR_STRIKES = 3` / `max_steps = 15` 熔断、启动 `open()` 挂起卡恢复）。

### 3.3 工具集（`src/tools/`）
- `builtin.rs`：`memory_update`（`add/replace/prefer/forget/supersede`，前置 `scan_threat` + `redact_text`）、`session_search`（FTS5 + `since`/`until` + 跨 Bot 分类只读授权）、`ask_user`（弹出结构化单选/多选卡片并挂起）、`list_bots`。
- `nas_sys.rs`：`nas_health`（`/proc/meminfo`、`/proc/loadavg`、`statvfs`、`hal_app`/`smartctl` 降级包装）、`qpkg_inspect`（只读解析 `/etc/config/qpkg.conf` INI）。
- `fs_steward.rs`：`fs_list_search`（过滤 `.@__thumb`、`@Recycle`、`#recycle`、`@Recently-Snapshot`、`._*`）、`fs_read_preview`（上限 `64 KB` + 二进制拒读 + `redact_text`）、`fs_organize_move`（禁跨挂载点、写 `undo_ledger`）、`fs_dedup_scan`（先按大小分组再流式 SHA-256，限单次扫描数防久占 IO）、`fs_delete`（风险级别强制标记 `ToolRisk::PhysicalDelete`）。

### 3.4 REST / SSE 端点（`0.0.0.0:8630`）
- **鉴权与系统**：`POST /api/auth/pair`、`POST /api/auth/login`、`POST /api/auth/logout`、`GET /api/bootstrap`、`GET /api/events`（SSE 排除 gzip）、`GET /api/audit`、`GET /api/nas/overview`。
- **设置**：`PUT /api/settings/providers`、`POST /api/settings/providers/{id}/probe`、`GET/PUT /api/settings/roots`。
- **角色、群聊与会话**：`POST/PATCH /api/bots`、`/api/bots/{bot_id}`、`GET/POST/PATCH/DELETE /api/rooms`、`POST /api/bots/{bot_id}/threads`、`PATCH/DELETE /api/threads/{thread_id}`、`GET /api/threads/{thread_id}/messages`、`POST /api/threads/{thread_id}/turns`、`POST /api/threads/{thread_id}/interrupt`。
- **记忆、审批与撤销**：`GET/PUT /api/bots/{bot_id}/memory/file?path=`（强制 `expectedHash`，冲突返回 `409` + `currentText`）、`POST /api/bots/{bot_id}/memory/tidy`、`GET/POST /api/bots/{bot_id}/memory/journal` & `.../revert`、`GET/PUT /api/shared-memory/{name}`、`POST /api/requests/{req_id}/respond`、`GET/POST /api/undo` & `/api/undo/{undo_id}/revert`。
- **核心 SSE 事件**：`content.delta`、`item.started`、`item.completed`、`request.opened`、`request.resolved`、`undo.recorded`、`memory.updated`、`resync_required`。

### 3.5 QPKG 自动化
- `.github/workflows/build-qpkg.yml`（`ubuntu-24.04-arm` → `node:22-alpine` → `rust:1.96-alpine` → `alpine:3.20` QDK2）及 `.github/qpkg/{qpkg.cfg, package_routines, shared/QnapAgent.sh}`。

---

## 4. 前端 UI 设计（`web/`）

采用 **Preact 10 + `@preact/signals` + TypeScript + Vite + Tailwind CSS v4**（含 `manifest.json` PWA 与 `rust-embed` 内嵌）。

- `api/client.ts`（统一处理 `401`/`409`/`503` 与 `sendId`）、`state/store.ts`（Single-SSE Reducer + `resync_required` 自动重拉）。
- `AuthScreen`：首次配对初始化与密码登录。
- `Sidebar.tsx`：置顶 Bot 磁贴（小智/小维/小知）、`#家庭中枢` 等群聊室创建/编辑、角色专属色、线程 CRUD 与底部入口。
- `ChatStream.tsx`：流式 Markdown（`marked` + `DOMPurify`）、思考折叠、`steer` 输入框与停止按钮、群聊多角色气泡抬头、`@` 成员自动补全弹层。
- `InlineCards.tsx`：工具执行折叠胶囊、内联审批卡（含 15 分钟倒计时）、结构化提问单选/多选卡、「已执行 · 撤销」回执条。
- `BotPanel.tsx`：右侧详情面板（模型切换、`Full` / `Ask` 开关、200 行记忆进度条 `<80%` 灰 / `80–99%` 琥珀 / `100%` 红、在线编辑与 `409` 冲突对比保留草稿、手动「一键整理」、记忆日记与一键 Undo）。
- `UndoDrawer.tsx` & `SettingsModal.tsx`：全局撤销账本抽屉、Provider 配置/探测、双主题切换、低压提示条、共享目录白名单（含按 Bot 子集勾选）与 NAS 概览轻量卡片。

---

## 5. 内部里程碑与实施任务拆解

为保持开发节奏清晰可控，Stage 1 内部按 **M1a → M1b → M1c** 三个递增检查点推进：

- **M1a（底座与单聊）**：
  1. 初始化 `Cargo.toml`、`src/config.rs`、`src/contracts.rs` 与 `.github/qpkg/` 打包脚本模板。
  2. 实现 `src/storage/`（`core.db` + `messages.db` Schema v1、DB Actor 脏标记 Checkpoint、防爆破登录与 PBKDF2 会话）。
  3. 实现 `src/adapters/{llm, security, channel}.rs`（`vault.bin` `ChaCha20-Poly1305` + `redact_text` + `LlmGateway` 流式与探测）。
  4. 实现 `src/orchestrator/{bus, prompt_split, provenance, pressure, runtime}.rs`、`src/routes/` 与 `web/` 基础骨架，跑通配对登录与 **🧭 小智** 流式对话/`steer`。
- **M1b（四层记忆与安全治理）**：
  5. 接入 `src/adapters/memory.rs`（`zeroclaw-memory` 装饰链）与 `cjk_tokenize()` Bigram 分词器，实现 `memory_layers.rs`（预算校验、原子滚存 `archive.md`、48h 简报、`expectedHash` 乐观锁与 `memory-journal`）。
  6. 实现 `safety_floor.rs`、`broker.rs`、`undo.rs`、`builtin.rs` 工具（`memory_update`/`session_search`/`ask_user`/`list_bots`）及 ReAct 5 步安全流水线 + 循环熔断 + `open()` 挂起恢复。
  7. 补齐记忆/Bot/审批/Undo 接口与前端 `InlineCards.tsx`、`BotPanel.tsx`、`UndoDrawer.tsx`。
- **M1c（NAS 管家、群聊与 MVP 收口）**：
  8. 预置 **🛠️ 小维**、**📂 小知** 与 `#家庭中枢` 群聊室，实现 `src/orchestrator/router.rs`（`@` 并行派发与重名消歧）。
  9. 实现 `src/tools/nas_sys.rs` 与 `src/tools/fs_steward.rs`（`cap-std` `O_NOFOLLOW` 封装、噪音过滤、64 KB 脱敏预览、可逆移动、查重与强制审批删除），扩展 `undo.rs` 支持 `fs_move` `inode`/`size` 回滚。
  10. 补充 `/api/settings/roots`、`/api/rooms`、`/api/nas/overview` 及前端群聊/白名单 UI；配置 `.github/workflows/build-qpkg.yml` 完成联调与 TS-428 真机打包发布 `v0.1.0-mvp`。

---

## 6. 测试与验收门禁（MVP 正式收口）

- **底座与流式测试**：DB 迁移幂等、空载 60s 零 WAL Checkpoint、`vault.bin` 加解密与 `redact_text`、`escape_notes` 同形字防伪、SSE 50ms 合并与 `Last-Event-ID` 重放、`sendId` 幂等与运行中 `steer` 注入。
- **记忆与检索测试**：中文片名/IP/路径 Bigram FTS5 召回命中；写入第 201 行时先写 `archive.md` 再更新 `MEMORY.md`，无日期铁律保留完好；`forget` 清除后不再被召回；`expectedHash` 过期返回 `409`。
- **安全对抗与防逃逸测试**：`ScannedMemory` 拦截提示注入记忆；`InfoOnly` 上下文尝试调用写工具返回拦截并写入 `audit_log`；`ApprovalBroker` 并发双点只消费一次、15m 超时自动拒接；白名单内构造指向 `/etc/config`、`vault.bin` 与 `/tmp` 的软链全部拦截并返回 `403`；验证 `.@__thumb`、`@Recycle` 被跳过。
- **Undo、强制审批与群聊 E2E**：`Full` 模式下 `fs_organize_move` 免批执行 → 点击「撤销」无损还原原路径；`fs_delete` 仍强制弹出审批卡，拒绝后文件完好、批准后删除；`@小维 @小知` 并行回复互不串味；缺 `smartctl` 环境 `nas_health` 优雅降级返回 `unavailable`。
- **构建与 TS-428 真机门禁**：`cargo test`、`cargo build --release`、`pnpm --dir web build`、`sh -n .github/qpkg/shared/QnapAgent.sh .github/qpkg/package_routines` 全绿；CI `file` 强断言 `ELF 64-bit LSB`、`ARM aarch64`、`statically linked`；静态包 `<= 25 MB`、`/tmp` 零写入、空闲 **`<= 35 MB RSS`**、3 角色并发峰值 **`<= 75 MB RSS`**，升级重装 `.qpkg` 后 `data/` 完整保留。
