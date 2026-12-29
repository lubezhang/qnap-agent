# QNAP NAS 多角色 AI Agent 插件（QnapAgent）系统架构设计文档

> **文档状态**：定稿 v2.0（合并自原 `system-architecture.md` 与 `tech-stack.md`，已去重并统一全部技术选型与架构契约）  
> **定位**：运行在 **QNAP TS-428（ARM64 / 2 GB 内存 / QTS 4.3.6）** 上的原生 `.qpkg` 插件——**基于 `ZeroClaw` 核心 Crates 底座 + `OpenMausBot` 多角色协作编排与透明记忆体验**，兼具 NAS 全能管家与影音获取入库闭环（预留未来家庭局域网跳板扩展点）。  
> **配套文档**：[全量功能需求（PRD）](../requirements/2026-12-28-full-prd/full-prd.md)（3 阶段实施计划索引见 PRD 第 5 节）

---

## 1. 目标定位、宿主硬件红线与核心架构决策（ADR）

### 1.1 目标宿主 TS-428 硬件与系统红线

一切架构与技术选型均须服从目标宿主 **QNAP TS-428** 的物理边界，并参考同机已验证的 `qnap-media-hub` 基线（全静态单二进制 ~11 MB，**实测闲置 RSS ~7.7 MB**）：

| 维度 | 宿主事实 | 架构级硬约束 |
| :--- | :--- | :--- |
| **SoC / CPU** | Realtek RTD1296（4 核 ARM Cortex-A53 @ 1.4GHz，`aarch64`），弱单核、无重型 SIMD、部分配置缺 AES 硬件扩展 | Tokio 显式配置 `worker_threads(2)`；对称加密优先选纯软比 AES-GCM 快 3 倍以上的 **`ChaCha20-Poly1305`**；**严禁**本地大模型 / 本地 ONNX Embedding / 本地 Chromium |
| **内存边界** | 物理总内存 **2 GB**，扣除系统与现有服务后**可用约 1 GB** | 空闲常驻 **`<= 35 MB RSS`**，3 Bot 并发峰值 **`<= 75 MB RSS`**；**1 Bot = 1 `tokio` 异步协程**（数 KB 栈开销），严禁按 Bot 拉起外部 CLI 子进程、Docker、JVM 或 Python |
| **固件 / 内核** | **QTS 4.3.6（Build 20190531）**，Linux 4.2.x 老内核、老 `glibc < 2.28`、老 OpenSSL（不支持现代 TLS 1.3 及新根证书） | 必须 **`aarch64-unknown-linux-musl` 全静态编译 + `rustls + ring`（内嵌 Mozilla CA）+ `rusqlite (bundled)`**；禁用 `io_uring`、cgroup v2 PSI 与 `bubblewrap`；压力监测改读 `/proc/meminfo` + `/proc/loadavg` |
| **RAM Disk 与硬盘休眠** | `/` 与 `/tmp` 为极小系统内存盘；数据盘以机械硬盘为主 | 所有数据库、WAL、NDJSON 事件日志与 `TMPDIR` **100% 强制落盘 `${QPKG_DIR}/data/`**；SQLite 关闭 `wal_autocheckpoint`，无写入零触盘以保护机械盘休眠 |

### 1.2 核心架构决策摘要（ADR 总表）

| 编号 | 决策项 | 定版方案 | 核心依据与取舍 |
| :--- | :--- | :--- | :--- |
| **ADR-01** | **底层 Agent Harness 底座** | **`ZeroClaw`（Crate 组合模式）** | 新建干净的 `qnap-agent` 仓库，按需精准组合 `zeroclaw-{providers, memory, security, runtime}`（Phase 3/4 可选 `zeroclaw-a2a`）；关闭其余无关通道、Tauri 桌面与重型数据库。省去 ~60% 底层重复造轮子，同时上层编排 100% 自主可控。 |
| **ADR-02** | **交互入口与分阶段** | **聚焦内嵌 Web / PWA 三栏工作台 + 站内通知中心** | 不接入第三方商业 IM；架构保留抽象 `ChannelAdapter` 插槽以利后续通用通知扩展。外网按需通过用户自建 Tailscale / WireGuard / HTTPS 反代访问，本机事件回调直接复用 `axum` 隔离 Webhook（`127.0.0.1:8631`）。 |
| **ADR-03** | **Web 前端技术栈** | **Preact 10 + `@preact/signals` + TypeScript + Vite + Tailwind CSS v4** | 构建后 Gzip 仅 `~80–150 KB`，经 `rust-embed` 内嵌进静态二进制，NAS 零 Node 依赖；Signals 细粒度更新保证流式打字机与审批卡零卡顿；严格遵循 **HTTP Commands + 单条 `/api/events` SSE Reducer**。 |
| **ADR-04** | **多 Bot 记忆融合** | **`zeroclaw-memory` 底层隔离/防投毒 × `OpenMausBot` 四层透明 Markdown** | 底层复用 `AgentScopedMarkdownMemory`（分类只读授权）+ `SqliteMemory`（`NoopEmbedding` 零向量 FTS5）+ `ScannedMemory`（双链路防投毒）；上层组织 `ABOUT_ME.md` + `TEAM.md`（6 KB）+ 私有 `MEMORY.md`（200 行 / 24 KB）+ `threads/<id>.md` + 48h `Recent-work brief`。**MVP 仅显式写入 + 手动整理（零后台额外 Token 消耗）**。 |
| **ADR-05** | **权限审批与安全** | **默认 `Full Access + Undo` + 三条不可绕过红线** | 常规读写（下载、硬链接归档、目录整理、记忆/配置变更）默认自动执行并落库 `undo_ledger`（一键回滚）+ 哈希链 `audit_log`；任意 Bot/会话支持随时降级为 `Ask`。**不可绕过红线**：① `Safety Floor` & `cap-std` 目录句柄沙箱 & Vault 凭据隔离；② 物理删除文件始终强制弹 `ApprovalBroker` 审批卡；③ 来源防伪标签严禁外部数据借权。 |
| **ADR-06** | **核心业务闭环与扩展** | **PT 检索 + Transmission → 同卷硬链接 → `qnap-media-hub`** | 复用 `person-agent` 的 NexusPHP PT 解析（`pthome`、`novahd` Profile + 豆瓣校验）与 Transmission RPC 迁移为纯 Rust 工具，联动同机 `qnap-media-hub`（`127.0.0.1:8620`）。未来家庭设备跳板（WOL / `russh` / Remote MCP）仅预留 `ToolAdapter` / `DeviceRegistry` 扩展点，Phase 4 按需落地。 |

---

## 2. 总体分层架构与项目目录结构

### 2.1 分层架构拓扑

```mermaid
flowchart TB
    subgraph Entry["交互层（内嵌 Web/PWA + 本机隔离 Webhook）"]
        WEB["Preact 10 + Signals + Tailwind v4<br/>(三栏聊天工作台 / PWA / 站内通知 · :8630)"]
        WH["受限本地 Webhook 接收器<br/>(仅 127.0.0.1:8631 · Axum · Transmission 回调)"]
    end

    subgraph Orch["自建 Grok Bot 多角色编排层（100% 自主可控业务代码）"]
        CH["统一 ChannelAdapter 路由槽 & Provenance 防伪打标器<br/>([From who · what · authority] + 同形字转义)"]
        ROSTER["Bot Roster & Room Manager<br/>(小智 / 小影 / 小维 / 小知 · 路由 1.5s Fail-open)"]
        PROMPT["PromptSplit 三段式缓存切分器<br/>(systemStable / Volatile / Roster / 48h 简报 / Recall)"]
        RUNTIME["Store-only Assignment 状态机 & Inbox 唤醒器<br/>(tick() 调度 · outward 副作用防重放 · steer 插话)"]
        BUS["Canonical EventBus<br/>(50ms Delta 合并 · 密钥脱敏 · NDJSON · Single-SSE)"]
        BROKER["ApprovalBroker 审批与提问网关<br/>(默认 Full Access · 物理删除强制弹卡 · 15m 超时)"]
        UNDO["UndoLedger 可逆操作账本 & Hash-Chain AuditLog"]
    end

    subgraph Base["ZeroClaw Crate 组合底座层（反腐层 Trait 封装 · 零 OpenSSL）"]
        ZC_PROV["zeroclaw-providers<br/>(OpenAI / DeepSeek / Claude / Gemini / Ollama)"]
        ZC_MEM["zeroclaw-memory<br/>(AgentScopedMarkdown + Sqlite FTS5 + ScannedMemory)"]
        ZC_SEC["zeroclaw-security<br/>(ChaCha20-Poly1305 Vault + cap-std O_NOFOLLOW 沙箱)"]
        ZC_RT["zeroclaw-runtime<br/>(工具循环辅助 / Cron 调度 / 心跳 / 熔断原语)"]
        ZC_A2A["zeroclaw-a2a [Phase 3/4 可选]<br/>(标准 Agent-to-Agent 协同协议)"]
    end

    subgraph Tools["QNAP 专属工具适配层（Typed Tool Registry）"]
        T_NAS["NAS 运维巡检工具 [Phase 1]<br/>(qpkg.conf 发现 · SMART/温度/内存/空间)"]
        T_FS["白名单文件治理工具 [Phase 1]<br/>(检索/预览/整理重命名 Undo · 删除强制审批)"]
        T_MEDIA["影音获取入库闭环 [Phase 2]<br/>(NexusPHP PT 解析 · Transmission RPC · 硬链接 · MediaHub)"]
        T_EXT["未来跳板扩展点 [Phase 4 预留]<br/>(DeviceRegistry · WOL · russh · rmcp Remote MCP)"]
    end

    subgraph Store["硬盘持久化层（${QPKG_DIR}/data · 升级永不删除）"]
        DB_CORE[("core.db<br/>bots / rooms / threads / assignments<br/>inbox / undo_ledger / audit_log")]
        DB_MSG[("messages.db<br/>messages / messages_fts (CJK Bigram)<br/>command_receipts")]
        WS["workspaces/<bot_id>/<br/>SOUL.md · MEMORY.md (200行) · topics · archive<br/>ABOUT_ME.md · TEAM.md · memory-journal/"]
        VAULT[("vault.bin<br/>加密凭据库 (0600)")]
    end

    WEB & WH <--> CH
    CH --> ROSTER --> RUNTIME
    RUNTIME <--> PROMPT
    RUNTIME <--> ZC_PROV
    PROMPT <--> ZC_MEM
    RUNTIME <--> BROKER
    BROKER --> ZC_SEC
    ZC_SEC --> T_NAS & T_FS & T_MEDIA & T_EXT
    BROKER & T_FS & T_MEDIA --> UNDO
    RUNTIME & BROKER & UNDO --> BUS --> WEB
    RUNTIME & UNDO & ROSTER <--> DB_CORE
    CH & BUS & ZC_MEM <--> DB_MSG & WS
    ZC_SEC <--> VAULT
    ZC_RT -.->|"Cron / 巡检"| RUNTIME
    ZC_A2A -.->|"预留"| T_EXT
    T_MEDIA <-->|"127.0.0.1:8620"| HUB["qnap-media-hub QPKG"]
    T_MEDIA <-->|"RPC"| TR["Transmission QPKG"]
```

### 2.2 推荐仓库目录结构

```text
qnap-agent/
├── Cargo.toml                      # edition = "2024", rust-version = "1.96.0", 锁定 zeroclaw-* features
├── .github/
│   ├── workflows/build-qpkg.yml    # ubuntu-24.04-arm: node:22 -> rust:1.96-alpine -> alpine:3.20 QDK2
│   └── qpkg/                       # qpkg.cfg / package_routines / shared/QnapAgent.sh
├── docs/
│   ├── architecture/
│   │   └── system-architecture.md  # 本文档（唯一架构与技术选型真源）
│   └── requirements/
│       └── 2026-12-28-full-prd/
│           ├── full-prd.md         # 全量需求总纲
│           ├── stage1-plan.md      # Stage 1：MVP 核心闭环
│           ├── stage2-plan.md      # Stage 2：影音闭环与站内通知
│           └── stage3-plan.md      # Stage 3：深度协作、自动化与全屋跳板
├── src/
│   ├── main.rs                     # 唯一组合根，显式 worker_threads(2) 与优雅停机排空
│   ├── config.rs                   # 启动配置与路径锚定（强制拒绝 /tmp）
│   ├── contracts.rs                # 领域核心契约（RuntimeEvent / BotProfile / ToolSpec / UndoEntry）
│   ├── adapters/                   # ZeroClaw 反腐层
│   │   ├── llm.rs                  # zeroclaw-providers -> LlmGateway Trait
│   │   ├── memory.rs               # zeroclaw-memory -> MemoryEngine Trait
│   │   └── security.rs             # zeroclaw-security -> SandboxVault Trait
│   ├── orchestrator/               # OpenMausBot 风格多角色编排层
│   │   ├── bus.rs                  # Canonical EventBus（50ms Delta 合并 + redact + NDJSON + SSE）
│   │   ├── prompt_split.rs         # systemStable / Volatile / Roster SHA-256 指纹切分
│   │   ├── router.rs               # Roster、Room 路由（@点名 / Lead / 1.5s Auto Decider）
│   │   ├── runtime.rs              # Store-only tick() 状态机、Assignment 树、steer、outward 防重放
│   │   ├── memory_layers.rs        # 四层 Markdown 编排、200 行滚动归档、48h 简报、CJK Bigram、Journal
│   │   ├── provenance.rs           # [From who · what · authority] 防伪打标与同形字转义
│   │   ├── broker.rs               # ApprovalBroker（oneshot）+ Full Access + 物理删除强制拦截
│   │   ├── safety_floor.rs         # QTS 核心路径硬保护 + 防 SSRF 校验
│   │   ├── undo.rs                 # UndoLedger 执行、校验与一键回滚引擎
│   │   └── pressure.rs             # Linux 4.2 /proc/meminfo & /proc/loadavg 内存低压保护阀
│   ├── storage/                    # 双 SQLite 库（core.db + messages.db）与防唤醒 WAL Checkpoint 器
│   ├── tools/                      # QNAP 专属业务工具（schemars 强类型 + Undo 支持）
│   │   ├── builtin.rs              # memory_update / session_search / ask_user / list_bots / coordinate_bots
│   │   ├── nas_sys.rs              # qpkg.conf 解析、SMART/温度/内存/卷容量巡检
│   │   ├── fs_steward.rs           # 白名单目录搜索/预览/可逆移动重命名/强制审批物理删除
│   │   ├── media/                  # [Phase 2] 迁移自 person-agent 的影音闭环模块
│   │   │   ├── pt_nexusphp.rs      # NexusPHP 解析 + pthome/novahd Profile + 豆瓣校验
│   │   │   ├── transmission.rs     # Transmission RPC（添加/列表/观测/完成核验）
│   │   │   ├── media_hub.rs        # 对接同机 qnap-media-hub (127.0.0.1:8620)
│   │   │   └── archive.rs          # 同卷 std::fs::hard_link 零拷贝归档 + Undo 绑定
│   │   └── bastion/                # [Phase 4 预留] DeviceRegistry + WOL + russh + rmcp Client
│   ├── routes/                     # Axum REST/SSE 路由（:8630 主服务 + :8631 隔离 Webhook）
│   └── web.rs                      # rust-embed 托管 web/dist 静态资源与 SPA Fallback
└── web/                            # Preact 10 + @preact/signals + TS + Vite + Tailwind CSS v4
```

---

## 3. 技术栈选型、ZeroClaw 组合边界与 `Cargo.toml` 蓝图

### 3.1 运行时语言与 Agent Harness 路线对比

| 评估对象 | 关键指标 / 特性 | TS-428 与需求适配评价 | 结论 |
| :--- | :--- | :--- | :--- |
| **语言：Rust（`aarch64-unknown-linux-musl`）** | 闲置 25–35 MB（`qnap-media-hub` 实测 7.7 MB）、零 GC 毛刺、`rusqlite (bundled)` 原生静态编译 | 100% 纯静态 ELF 零 `glibc` 依赖；与 `qnap-media-hub` 完全复用工具链、CI 与 QDK2 打包脚本 | **【定版】** |
| **语言：Go（`CGO_ENABLED=0`）** | 闲置 35–75 MB（带 GC 堆底噪）、纯 Go `modernc.org/sqlite` 写入略慢且体积偏大 | 交叉编译顺畅，但与现有 `qnap-media-hub` 技术栈割裂，须维护两套体系 | 【备选对照】 |
| **语言：Node.js 22/24 / Python** | V8 单进程底噪 90–160 MB；Python 解释器 + 依赖栈 120–300+ MB；Node 22/24 需 `glibc >= 2.28` | 在 QTS 4.3.6 老 `glibc` 与 1 GB 可用内存下极易 OOM 或无法启动（故无法直接运行 `OpenMausBot` / `person-agent` 原生服务端） | 【淘汰】 |
| **Harness：`ZeroClaw` Crate 组合模式** | ~34k Stars，Apache-2.0/MIT，原生验证 `aarch64-musl`；内置 20+ 模型流、`cap-std` 沙箱、`AgentScopedMarkdown`、`ScannedMemory` | 省去 ~60% 底层基建代码；配合薄反腐层与自建 `OpenMausBot` 编排层，兼顾成熟度与可控性（代价：跟随 `rust 1.96 / edition 2024`） | **【定版】** |
| **Harness：纯零耦合自研** | ~600 行 ReAct 循环，二进制可压至 ~12–16 MB | 依赖最轻，但重复造模型适配、沙箱与防投毒轮子，MVP 周期显著拉长 | 【备选】 |
| **SDK：`rig-core` + `rig-sqlite`** | 纯 LLM 调用开发库（非完整 Harness） | 无审批挂起、沙箱、脱敏与崩溃防重放，且黑盒封装 Tool Loop 阻碍 `PromptSplit` / `steer` | 【淘汰】 |
| **其他：`Goose (oi-kit)` / `Codex` / `IronClaw`** | 偏多 stdio 子进程 / `bubblewrap` 强依赖 / WASM + Postgres | 依赖老内核不支持的特性或资源过重，与低配 NAS 管家错配 | 【淘汰】 |

### 3.2 `ZeroClaw` Crate 组合裁剪矩阵与反腐层（ACL）

业务层（`src/orchestrator/`、`src/tools/`、`src/routes/`）**严禁直接暴露 `zeroclaw_*` 内部类型**，统一经 `src/adapters/` 下 4 个薄 Trait（`LlmGateway`、`MemoryEngine`、`SandboxVault`、`ChannelAdapter`）隔离上游 API 演进：

| 上游 Crate | 启用阶段 | 启用 Features（最小化裁剪） | 显式禁用项 | 承担职责 |
| :--- | :--- | :--- | :--- | :--- |
| `zeroclaw-providers` | Phase 1 | `rustls-tls-webpki-roots-no-provider`, `__rustls-ring` | 非必要供应商 SDK、本地推理 | OpenAI（Chat/Responses）、DeepSeek、Claude、Gemini、OpenRouter、Ollama 统一流式/非流式驱动与故障退避 |
| `zeroclaw-memory` | Phase 1 | 默认（`rusqlite bundled`） | `memory-postgres`, `memory-mariadb`, Qdrant | `AgentScopedMarkdownMemory`、`SqliteMemory`（`NoopEmbedding` 零向量）、`ScannedMemory` 防投毒扫描与 `budget` 截断 |
| `zeroclaw-security` | Phase 1 | `chacha20poly1305`, `cap-std` | `bubblewrap` 等非兼容内核沙箱 | `ChaCha20-Poly1305` + `zeroize` 凭据保护、`cap-std` `O_NOFOLLOW` 文件句柄沙箱与风险评估基元 |
| `zeroclaw-runtime` | Phase 1 | `default-features = false`（最小核心） | Tauri RPC、桌面桥接、硬件串口 | 工具调度契约、Cron 定时巡检原语（Phase 2/3 开启）、异常分类 |
| `zeroclaw-a2a` | Phase 3/4 | `default-features = false`（按需开 `a2a-server`） | — | 可选用于与局域网其他主机外部 Agent 互通标准 A2A 协议 |

### 3.3 后端全栈核心 Crate 选型与避坑铁律

> **TLS 铁律**：所有 HTTPS 依赖一律 `default-features = false` 并显式切到 **`rustls-tls-webpki-roots-no-provider` + `__rustls-ring`**，确保依赖树 **0 个 `openssl-sys`**、**0 个动态 `.so`**。

| 分层 | 选型 Crate / 方案 | 版本 / Feature 要点 | 避坑与选型理由 |
| :--- | :--- | :--- | :--- |
| **异步运行时** | `tokio` + `tokio-util` | `1` / `0.7`（按需开 `rt-multi-thread, fs, io-util, signal, sync, time, net, process`） | `main.rs` 显式设 **`worker_threads(2)`**，匹配 4 核 A53 并压低线程栈内存 |
| **Web / SSE / 内嵌** | `axum 0.8` + `tower-http 0.6` + `rust-embed 8` + `mime_guess 2` | `axum`: `ws`；`tower-http`: `cors, trace, compression-gzip` | 与 `qnap-media-hub` 一致；SSE 响应需排除 gzip 压缩；`rust-embed` 单文件内嵌前端 |
| **HTTP 客户端** | `reqwest 0.12` | `default-features = false`, `json, stream, rustls-tls-webpki-roots-no-provider, __rustls-ring, socks` | 内置 Mozilla 根证书 + TLS 1.3，支持 HTTP/SOCKS5 代理与流式响应 |
| **数据库 & 检索** | `rusqlite 0.41` + 自研 ~80 行 CJK Bigram 分词 | `bundled, fts5, functions` | **单写连接 + `spawn_blocking`（或专用 DB Actor 线程）** 杜绝 `SQLITE_BUSY`；零词典分词替代吃几十 MB 内存的 `jieba-rs` 与本地向量库 |
| **Schema & 配置** | `serde 1` + `serde_json 1` + `schemars 1` + `toml 1` | `derive` | 编译期由 Rust Struct 派生严格 JSON Schema |
| **加密与沙箱** | `chacha20poly1305 0.11` + `pbkdf2 0.12` + `sha2 0.10` + `hmac 0.12` + `rand 0.10` + `zeroize 1` + `cap-std 4` | `chacha20poly1305`: `alloc, zeroize` | Cortex-A53 纯软最优对称加密；`zeroize` 用完即擦内存；`cap-std` 内核句柄层防软链逃逸 |
| **日志/脱敏/基础** | `tracing` + `tracing-subscriber` + `tracing-appender` + `regex 1.10` + `uuid 1` (`v4, v7`) + `chrono 0.4` + `clap 4` | 日志按日/大小轮转 | `uuid v7` 时间有序利好 SQLite 主键局部性；`regex` 负责 `redact` 敏感信息脱敏 |
| **Phase 2 扩展** | `croner 2`、`scraper 0.22`、`cookie 0.18`（`:8631` Webhook 直接复用 `axum`） | 全部纯 Rust | `scraper` CSS 选择器对齐 `person-agent` 的 `cheerio`；`croner` 对齐 `OpenMausBot` Cron 语法 |
| **Phase 4 扩展** | `russh 0.49` + `russh-keys 0.49`、`rmcp` (`client`, Streamable HTTP)、原生 `UdpSocket` (WOL) | 全部纯 Rust | 彻底绕开 QTS 老旧系统 `ssh`；WOL 仅 102 字节 UDP Magic Packet 零额外依赖 |

### 3.4 `Cargo.toml` 生产级蓝图模板（Phase 1 直接可用）

```toml
[package]
name = "qnap-agent"
version = "0.1.0"
edition = "2024"
rust-version = "1.96.0"
description = "Grok-Bot-style multi-agent QPKG powered by ZeroClaw core crates for ARM64 QNAP NAS"

[dependencies]
# ZeroClaw 核心底座 Crates（锁定 tag/rev，严禁全量开启无关通道或重型 DB）
zeroclaw-providers = { git = "https://github.com/zeroclaw-labs/zeroclaw", tag = "v0.9.1" }
zeroclaw-memory = { git = "https://github.com/zeroclaw-labs/zeroclaw", tag = "v0.9.1", default-features = false }
zeroclaw-security = { git = "https://github.com/zeroclaw-labs/zeroclaw", tag = "v0.9.1" }
zeroclaw-runtime = { git = "https://github.com/zeroclaw-labs/zeroclaw", tag = "v0.9.1", default-features = false }

# 异步运行时（main 中显式配置 worker_threads(2)）
tokio = { version = "1", features = ["rt-multi-thread", "macros", "fs", "io-util", "signal", "sync", "time", "net", "process"] }
tokio-util = { version = "0.7", features = ["io"] }
futures-util = "0.3"

# Web / SSE / WebSocket 服务与静态资源内嵌
axum = { version = "0.8", features = ["ws"] }
tower-http = { version = "0.6", features = ["cors", "trace", "compression-gzip"] }
rust-embed = "8"
mime_guess = "2"

# HTTP 客户端（强制禁用默认 OpenSSL，统一 rustls + ring）
reqwest = { version = "0.12", default-features = false, features = ["json", "stream", "rustls-tls-webpki-roots-no-provider", "__rustls-ring", "socks"] }

# 嵌入式 SQLite + FTS5 全文检索引擎（core.db + messages.db）
rusqlite = { version = "0.41", features = ["bundled", "fts5", "functions"] }

# 序列化、配置与工具 Schema 生成
serde = { version = "1", features = ["derive"] }
serde_json = "1"
schemars = "1"
toml = "1"

# 安全加密保险箱（Cortex-A53 纯软最优：ChaCha20-Poly1305）与沙箱
chacha20poly1305 = { version = "0.11", default-features = false, features = ["alloc", "zeroize"] }
pbkdf2 = { version = "0.12", features = ["simple"] }
sha2 = "0.10"
hmac = "0.12"
rand = "0.10"
hex = "0.4"
zeroize = { version = "1", features = ["derive"] }
cap-std = "4"

# 日志、脱敏、时间、ID 与 CLI
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["env-filter", "fmt"] }
tracing-appender = "0.2"
regex = "1.10"
uuid = { version = "1", features = ["v4", "v7"] }
chrono = { version = "0.4", features = ["serde"] }
clap = { version = "4", features = ["derive", "env"] }

# --- Phase 2（定时任务 / PT 解析）按需启用 ---
# croner = "2"
# scraper = "0.22"
# cookie = "0.18"

# --- Phase 3/4（A2A / 局域网 SSH 跳板 / Remote MCP）按需启用 ---
# zeroclaw-a2a = { git = "https://github.com/zeroclaw-labs/zeroclaw", tag = "v0.9.1", default-features = false }
# russh = "0.49"
# russh-keys = "0.49"
# rmcp = { version = "0.1", features = ["client", "transport-streamable-http-client"] }

[dev-dependencies]
tempfile = "3"
tower = { version = "0.5", features = ["util"] }

[profile.release]
# 默认 opt-level = 3 兼顾 JSON/FTS5/TLS 吞吐；若二进制接近体积预算可切换为 "z"
opt-level = 3
lto = "thin"
codegen-units = 1
strip = true
panic = "unwind"
```

---

## 4. 多角色（Grok Bot）编排引擎与运行时状态机

### 4.1 预置家庭专职角色矩阵

在 Rust 单进程协程架构下，**1 个 Bot ≠ 1 个 OS 进程**，而是 `core.db` 中 1 条配置 + `workspaces/<bot_id>/` 1 个透明记忆目录 + 发言时按需派生的 1 个 `tokio` 异步任务。

| 角色 | 上线阶段 | 定位与职责 | 默认权限级别 | 独占工具白名单 | 文件 / 凭据沙箱范围 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **🧭 小智（Chief / 默认联系人）** | **Phase 1** | 日常私人助理、家庭群总协调（Chief of Staff）、全局偏好与团队协调 | `Full Access + Undo` | `list_bots`、`coordinate_bots`、`memory_update`、`session_search`、`ask_user`、`trigger` | 仅 `workspaces/xiaozhi/`，不直接持有业务目录或外部凭据 |
| **🛠️ 小维（NAS 运维专员）** | **Phase 1**（Phase 4 扩展跳板） | TS-428 磁盘温度 / SMART / 空间 / 内存 / 负载巡检、`qpkg.conf` 插件发现与诊断 | `Full Access + Undo` | `nas_health`、`qpkg_inspect`、`memory_update`、`session_search`、`ask_user`（Phase 4 追加 `lan_*`） | 只读访问 QTS 状态与 `/etc/config/qpkg.conf`；禁写系统目录 |
| **📂 小知（文件整理专员）** | **Phase 1** | 白名单共享目录检索、文本预览、批量重命名归档（自动进 `undo_ledger`） | `Full Access + Undo`（**物理删除强制弹卡**） | `fs_list_search`、`fs_read_preview`、`fs_organize_move`、`fs_dedup_scan`、`fs_delete`（强制审批） | `cap-std` `O_NOFOLLOW` 严格锁定在用户显式挂载的共享目录白名单 |
| **🎬 小影（影音获取专员）** | **Phase 2** | 查 `qnap-media-hub` 片库缺集 → PT 搜索与豆瓣核验 → Transmission 下载 → 同卷硬链接归档 → 触发定向刮削 | `Full Access + Undo`（**删除源文件强制弹卡**） | `media_hub_*`、`pt_search`、`pt_fetch_torrent`、`transmission_*`、`media_hardlink_archive` | 仅读下载完成目录、硬链接写入媒体库目录；仅可引用 `cred://pt/*` 与 `cred://transmission` |

### 4.2 多模型接入与 `PromptSplit` 三段式前缀缓存切分

- **算力定位**：云端 API 为主 + 局域网强算力（Mac/PC Ollama、vLLM）可配，**NAS 本机 0% 推理负载**。
- **双主力协议驱动**（经 `zeroclaw-providers` 封装）：
  1. **OpenAI-Compatible**：一套通吃 DeepSeek（含 `reasoning_content` 思考流）、OpenAI、xAI Grok API、OpenRouter、Gemini OpenAI 兼容端点、硅基流动及局域网 Ollama / vLLM；
  2. **Anthropic Messages**：原生支持 `cache_control: { "type": "ephemeral" }` 前缀缓存断点与 Extended Thinking 流式块。
- **`PromptSplit` 三段式切分**（复刻 `OpenMausBot` `prompt-split.ts` 并持久化 SHA-256 指纹回执）：
  1. **`systemStable`（字节级恒定）**：`SOUL.md` + 固定工具契约 + `PROVENANCE_PROMPT` 防伪声明。不含时间戳、易变记忆或花名册，最大化命中 Prefix Cache；
  2. **`systemRoster`（团队变更时更新）**：可用 Bot 名单与职责简介，仅在增删改 Bot 时以 `<system-reminder>` 增量注入；
  3. **`systemVolatile` + `Recall`（当轮消息前注入）**：`ABOUT_ME.md` + `TEAM.md`（6 KB）+ 私有 `MEMORY.md`（200 行）+ 当前 `threads/<id>.md` + **48h `Recent-work brief`** + 本轮 FTS5 召回碎片。仅指纹变化时重发动态上下文块。

### 4.3 `Store-only + tick()` 持久化状态机与崩溃防重放

铁律复刻 `OpenMausBot` `server/runtime/runtime.ts`：**数据库是唯一真相源，`tick()` 是唯一准入与派发点**。

```mermaid
stateDiagram-v2
    [*] --> queued: 用户发消息 / coordinate_bots 派单 / Webhook 唤醒
    queued --> running: tick() 校验并发槽位与内存低压阀后准入
    running --> needs_input: 物理删除强制审批 / Ask 模式 / ask_user 提问卡
    needs_input --> running: 用户点击卡片 (oneshot 唤醒)
    running --> waiting: 派发异步子任务或等待 Transmission 下载回调
    waiting --> resume: 所有 awaited 子任务写入 inbox
    resume --> running: tick() 携带子任务结果报告唤醒父 Bot
    running --> completed: 模型结束回复 (记录 TurnEvidence)
    running --> failed: 熔断 / 崩溃且已执行 outward 写操作 / 超时
    running --> cancelled: 用户点击 Stop 或父任务级联取消
```

- **死循环与重复错误熔断**：`NO_PROGRESS_STRIKES = 2`（连续 2 次续跑无成功工具调用）与 `SAME_ERROR_STRIKES = 3`（连续 3 次相同错误文本）强制终止。
- **运行中 `steer` 插话**：Bot 执行工具期间用户追加的消息暂存进 `asides` 队列，在当前工具批次返回后平滑拼入下一轮输入，不开竞态轮次。
- **启动对账 `open()` 与 `outward` 防重放**：执行外部写工具（如 `transmission_add`、`fs_organize_move`、`media_hardlink_archive`）时写入 `TurnEvidence.outward` 标签。若断电重启时某条 `Assignment` 停在 `running` 且 `outward` 非空 → **直接置为 `failed: outward action done`，绝不盲目重跑**；停在 `needs_input` 则自动恢复待处理审批/提问卡。

### 4.4 房间（Room）路由策略

- **显式 `@` 提及**：`@小影` 或 `@小智 @小维` 精确并行派发；
- **`Lead` 模式（MVP 默认）**：未 `@` 的消息交由主管（🧭 小智）接单，需要专员时调用 `coordinate_bots` 转发；
- **`Auto Room Router`（Phase 3 开启）**：调用轻量模型（`temperature: 0` + 严格 JSON Schema，硬超时 **`1500ms`**）评估成员匹配度；置信度 `>= 0.6` 直派专员，超时或异常 **Fail-open 无感回退**主管小智。

---

## 5. 汇聚事件总线（`EventBus`）、API 与单流 SSE 契约

### 5.1 EventBus 运行机制

- 使用 `tokio::sync::broadcast` 扇出标准 `RuntimeEvent`，对高频 `content.delta` 实施 **50 ms 合并窗口**（降低前端重绘与写盘频率）；
- 落盘 `data/events/<thread_id>.ndjson` 前强制经过 **`redact_secrets`** 脱敏，按单文件大小自动轮转封顶；
- 有界内存队列保护（超限丢弃非关键诊断帧并计数）；
- 单连接 `GET /api/events` 支持 **`Last-Event-ID`** 断线增量补帧。

### 5.2 核心 REST API 契约（`:8630`，均需 Session Cookie 或 Bearer 鉴权）

| 方法 | 路径 | 用途说明 |
| :--- | :--- | :--- |
| `POST` | `/api/auth/pair` / `/api/auth/login` | 首次配对码初始化密码 / 登录换取 HttpOnly Cookie |
| `GET` | `/api/bootstrap` | 一次性拉取 Provider 状态（仅布尔值，永不回传明文 Key）、Bot/Room 列表、活跃线程与待决卡片 |
| `GET` | `/api/events` | 全局单连接 SSE 事件流（支持 `Last-Event-ID` 断点续传） |
| `PUT` | `/api/settings/providers` | 保存/测试模型服务商配置与 API Key（经 Vault 加密落盘） |
| `POST/PATCH` | `/api/bots`、`/api/bots/{bot_id}` | 创建/更新 Bot 人设、模型、默认权限（`full` / `ask`）、工具白名单与共享目录范围 |
| `GET/POST` | `/api/rooms` | 创建/配置多 Bot 群聊室、成员与路由模式（`lead` / `auto`） |
| `GET/PUT` | `/api/bots/{bot_id}/memory/file?path=` | 读写四层 Markdown 文件；**写入携带 `expectedHash`（冲突返回 `409` 并保留草稿）** |
| `GET/POST` | `/api/bots/{bot_id}/memory/journal` & `.../revert` | 查看工作区外记忆变更日记并一键回滚指定条目 |
| `POST` | `/api/threads/{thread_id}/turns` | 发送消息（`sendId` 幂等去重；空闲启新 Turn，运行中自动转 `steer` 插话） |
| `POST` | `/api/threads/{thread_id}/interrupt` | 中止当前 Turn（级联取消未完成子派单） |
| `POST` | `/api/requests/{req_id}/respond` | 响应审批卡（`allow` / `deny`）或提问卡（`answer`） |
| `GET/POST` | `/api/undo`、`/api/undo/{undo_id}/revert` | 查询可逆操作账本并一键回滚文件移动、硬链接或配置变更 |
| `GET` | `/api/nas/overview` | 返回 TS-428 CPU/负载、可用内存、卷空间及已发现 QPKG 状态 |
| `GET/PUT/POST` | `/api/update/{status,config,check,install}` | GitHub Releases 自动更新状态、策略配置（Token 加密存 Vault）、手动检查与原地安全升级 |

### 5.3 隔离 Webhook 与标准 `RuntimeEvent`

- **隔离 Webhook 接收器（仅 `127.0.0.1:8631`）**：仅暴露 `GET /health` 与 `POST /hooks/{hook_id}`（强制 Bearer 校验），供本机 Transmission `script-torrent-done` 秒级回调唤醒 **🎬 小影**；
- **10 类标准 `RuntimeEvent`**：`turn.started` · `turn.completed` · `runtime.error` · `content.delta` (`assistant_text` / `reasoning_text`) · `item.started` · `item.completed` · `request.opened` · `request.resolved` · `undo.recorded` · `memory.updated`。

---

## 6. 混合四层多 Bot 记忆管理系统（`zeroclaw-memory` × `OpenMausBot`）

### 6.1 底层装饰链与四层透明 Markdown 布局

- **底层复用 `zeroclaw-memory` 装饰链**：
  `ScannedMemory`（写入与召回双链路防 Prompt Injection 投毒） → `AgentScopedMarkdownMemory`（按 `agent_id` 写入隔离 + 按 `categories` 标签跨 Bot 定向只读授权，如允许小影只读小维的 `#storage` 条目） → `SqliteMemory`（默认 `NoopEmbedding` 零本地向量内存占用）+ **自研 ~80 行 CJK Bigram 分词**灌入 FTS5。
- **上层四层透明文件布局**：

```text
${QPKG_DIR}/data/
├── shared_memory/
│   ├── ABOUT_ME.md                 # 第 1 层：全局主人画像与偏好（全员只读；forget 一次全穿 + 防复学黑名单）
│   └── TEAM.md                     # 第 2 层：家庭共享台账（硬上限 6 KB，存挂载卷规划/常用目录约定）
├── workspaces/<bot_id>/
│   ├── SOUL.md                     # 角色静态人设（进 systemStable 走缓存）
│   ├── MEMORY.md                   # 第 3 层：角色核心长期记忆（硬上限 200 行 / 24 KB，超限滚动至 archive.md）
│   └── memory/
│       ├── <topic>.md              # 按需加载主题笔记（YAML frontmatter: title/aliases）
│       ├── archive.md              # 历史归档与过期条目（不自动注入，FTS5 仍可召回）
│       ├── threads/<thread_id>.md  # 第 4 层：单会话独立笔记（仅当前 1:1 线程加载）
│       └── log/YYYY-MM-DD.md       # 每日极简工作日记（支撑 48h Recent-work brief）
└── memory-journal/<bot_id>.ndjson  # 独立于工作区之外，防 Bot 篡改；支持单条 Undo 回滚
```

### 6.2 写入策略、冲突保护与跨会话连续感

- **MVP 零后台 Token 消耗策略**：仅通过 **`memory_update`**（`add` / `replace` / `prefer` / `forget` / `supersede`）显式写入，或用户在 Web 右侧面板在线编辑（带 `expectedHash` 乐观锁防覆盖）；超过 **200 行 / 24 KB** 时同步把最旧带日期条目无损迁入 `archive.md`（手写无日期铁律永不淘汰）；面板提供「一键整理」按钮按需去重与清理过期项。
- **48 小时 `Recent-work brief`**：每轮自动注入该 Bot 过去 48h 在其他私聊/群聊中的最新结果摘要（最多 10 行 / ~350 tokens），消除跨窗口断片感。
- **Phase 3 可选自动提炼（Capture / Tidy）**：强制启用 `OpenMausBot` 群聊防幻觉规则——**仅主人原话**（带原文 `quote` 校验）可提炼为偏好，同伴 Bot 发言仅记录“已验证执行结果”或“主人拍板的决定”，并经 `ScannedMemory` 过滤外部网页/PT 标题投毒。

---

## 7. 安全架构：`Full Access + Undo` 与三条不可绕过红线

### 7.1 默认低打扰执行哲学（`Full Access + Undo`）

所有新建 Bot 默认运行于 **`Full Access + Undo`** 模式（可在任意 Bot 或单会话中随时一键切换回 `Ask`）：只读巡检、白名单目录整理/重命名、PT 检索、下发 Transmission 下载、同卷硬链接归档、记忆与 Bot 配置调整默认**直接执行不打断**，聊天流返回轻量 **「已执行 · 撤销」回执条**，并同步落库：
- `undo_ledger`（记录逆向操作：`move(dst -> src)`、`unlink(hardlink)`、恢复旧配置/记忆文本）；
- `audit_log`（SHA-256 哈希链防篡改审计日志）。

### 7.2 三条不可绕过安全红线

1. **红线一：`Safety Floor` + `zeroclaw-security` 物理边界**
   - 禁写 `/etc/config/*`（仅允许只读 `qpkg.conf`）、禁写 `/` 与 `/tmp` RAM Disk、禁读取/打印 `vault.bin` 或明文密钥；
   - 文件工具一律通过 `cap-std` 目录句柄 + `O_NOFOLLOW` 访问白名单共享目录，内核级杜绝软链逃逸；
   - API Key、PT Cookie、Transmission 密码经 `ChaCha20-Poly1305` 加密存盘于 `vault.bin`，LLM 与工具参数仅可见 **`cred://<alias>` 句柄**，发往上游瞬间解封并在内存 `zeroize` 擦除，返回文本经过 `redact_secrets` 脱敏。
2. **红线二：物理删除强制 `ApprovalBroker` 弹卡**
   - 一切不可逆数据丢失操作（`fs_delete`、删除媒体源文件、清空下载并删本地文件）**即使在 `Full Access` 下也始终强制挂起**，通过 `tokio::sync::oneshot` 等待用户在内联卡片点击 **「允许一次 / 拒绝」**（15 分钟超时自动拒绝）。
3. **红线三：来源防伪标签与防 Prompt Injection**
   - 所有非主人直发内容由宿主注入 **`[From <who> · <what> · <authority>]`**，并经 `escape_notes` 转义全角括号与同形异义字；
   - PT 网页标题、Webhook 载荷、外部 API 返回与同伴 Bot 汇报强制标记为 **`information only`** 并 JSON 字符串化，**永远不能借用主人权限或批准物理删除**。

### 7.3 TS-428 内存低压保护阀（`pressure.rs`）

每 5 秒轻量采样 `/proc/meminfo`（`MemAvailable`）与 `/proc/loadavg`：当可用内存 **`< 220 MB`** 时，暂停非紧急并发 Turn 准入与手动记忆整理，Web 顶栏温和预警，守护整机不 OOM。

---

## 8. 数据存储与 SQLite 防硬盘唤醒调优

两库存放于 `${QPKG_DIR}/data/db/`（权限 `0600`），采用**单写连接 + `spawn_blocking`（或专用 DB Actor 线程）**杜绝 `SQLITE_BUSY`：

```sql
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA busy_timeout = 3000;
PRAGMA temp_store = MEMORY;
PRAGMA cache_size = -4096;            -- 每库页缓存上限 4 MB
PRAGMA journal_size_limit = 16777216; -- WAL 上限 16 MB
PRAGMA wal_autocheckpoint = 0;        -- 禁用写时毛刺；后台每 60s 仅在存在未合并写入时执行 PASSIVE checkpoint，无写入零触盘保机械盘休眠
```

- **`core.db`（控制面与账本）**：`bots`（含跨 Bot 记忆只读 `grants_json`）、`rooms`、`threads`（JSON 主列 + `VIRTUAL GENERATED` 索引列 `order_at` / `archived_at` / `pinned`）、`assignments` + `assignment_events` + `inbox`（Partial Index: `WHERE status NOT IN ('completed','failed','cancelled')`）、`undo_ledger`、`audit_log`、`device_registry`（Phase 4 预留）。
- **`messages.db`（消息面与检索）**：`messages`（`(thread_id, id)` 主键、`messages_thread_at` 与未决卡片 Partial Index）、`messages_fts`（FTS5 + CJK Bigram 分词）、`command_receipts`（`send_id` 幂等去重）。

---

## 9. 核心业务闭环与跨插件通信：PT → Transmission → 硬链接 → `qnap-media-hub`

### 9.1 跨插件 IPC 与外网接入原则

- **本机跨 QPKG 通信**：统一走 **`127.0.0.1` HTTP REST / JSON-RPC + Bearer Token** 与读取 `/etc/config/qpkg.conf` 服务发现；对方停服/升级时优雅降级，**绝不跨插件直写对方 SQLite**。
- **访问方式**：统一使用内嵌 **Web / 手机 PWA 工作台（`:8630`）** 与站内通知中心；不接入第三方商业 IM，外网访问由用户按需通过 Tailscale / WireGuard / 自建 HTTPS 反向代理安全接入。

### 9.2 端到端影音闭环时序（Phase 2 上线，**🎬 小影** 主导）

```mermaid
sequenceDiagram
    actor U as 用户 (Web / PWA)
    participant Y as 🎬 小影 (Media Bot)
    participant Hub as qnap-media-hub (:8620)
    participant PT as PT 站点 (NexusPHP)
    participant TR as Transmission RPC
    participant WH as 隔离 Webhook (:8631)
    participant FS as 同卷硬链接 & UndoLedger

    U->>Y: "帮我看看《黑暗物质》缺哪集，找 4K 中字补齐"
    Y->>Hub: GET /api/admin/media/search?q=黑暗物质
    Hub-->>Y: 已有 S01E01-E06，缺 S01E07-E09
    Y->>PT: pt_search (cred://pt/pthome + douban 核验 + 过滤 free/做种数)
    PT-->>Y: 候选种子列表 (标记 information only，防标题注入)
    Y->>TR: torrent-add (Full Access 默认直跑；记录 outward="transmission_add")
    Y->>U: 回复已下发信息 + 挂起 tracking (进入 waiting 释放协程资源)
    Note over TR,WH: 下载 100% 完成后由 Transmission script-torrent-done 秒级回调
    TR->>WH: POST /hooks/tr-done { hash, name, downloadDir }
    WH->>Y: 写入 inbox 唤醒小影 (resume)
    Y->>FS: 按媒体库命名规范执行 std::fs::hard_link (零拷贝保做种 + 写 undo_ledger)
    Y->>Hub: POST /api/admin/libraries/{id}/scan-path { path: ".../Season 1" }
    Hub-->>Y: 增量扫描与 TMDB 刮削完成 (新增 3 集)
    Y->>U: 推送："《黑暗物质》S01E07-E09 已入库，可直接观看！" (附 Undo 撤销硬链接按钮)
```

### 9.3 `person-agent` 迁移映射与 `qnap-media-hub` 对接契约

| 来源模块（`person-agent` TS） | 迁移目标（`qnap-agent` Rust） | 复用要点 |
| :--- | :--- | :--- |
| `pt-sites/adapters/nexusphp/` + `parsing/nexusphp.ts` | `src/tools/media/pt_nexusphp.rs` | `scraper`（对齐 `cheerio`）+ `cookie` |
| `pt-sites/profiles/{pthome,novahd}.ts` + `douban.ts` + `sorting.ts` | `src/tools/media/pt_nexusphp.rs`（配置化 TOML Profile） | 保留免费促销识别、做种/画质排序与豆瓣交叉校验 |
| `transmission/rpc.ts` + `adds.ts` + `torrent-observation.ts` | `src/tools/media/transmission.rs` | 复刻 `X-Transmission-Session-Id` 409 续签、幂等 Hash 核查与完成态证据校验 |

**同机 `qnap-media-hub`（`127.0.0.1:8620`）对接清单**：
- **直接复用既有接口**：`GET /api/admin/dashboard`、`GET /api/admin/media/{id}`、`POST /api/admin/libraries/{id}/refresh-metadata`、`POST /api/admin/media/{id}/subtitles/batch-download`。
- **仅需补充 2 个极薄增量接口**（沿用 Bearer 鉴权）：
  1. `GET /api/admin/media/search?q=<title>&year=<y>`：返回匹配条目 TMDB ID、分辨率及剧集已有集数数组（查重/补缺集）；
  2. `POST /api/admin/libraries/{id}/scan-path`：传入 `{ "path": "<abs_dir>" }` 触发单目录定向增量扫描刮削（避免全盘唤醒硬盘）。

### 9.4 未来全屋跳板扩展点预留（Phase 4）

不在 MVP/Phase 2 堆砌冗余实现，仅在 `src/tools/bastion/` 与 `core.db::device_registry` 预留 `ToolAdapter` 接口，后续按需无侵入接入局域网 WOL 唤醒、纯 Rust `russh` 运维与 `rmcp`（Streamable HTTP）动态挂载家里 Mac/PC 的重算力 MCP 工具。

---

## 10. Web / PWA 前端架构

| 方案 | 技术栈 | 产物（Gzip） | 评价 | 结论 |
| :--- | :--- | :--- | :--- | :--- |
| **方案 A** | **Preact 10 + `@preact/signals` + TS + Vite + Tailwind CSS v4** | **~80–150 KB** | Preact 仅 3 KB；Signals 细粒度更新保证流式气泡、工具胶囊、审批卡与记忆编辑器无整树重绘；支持 PWA 桌面安装；`rust-embed` 内嵌，NAS 零 Node 依赖 | **【定版】** |
| **方案 B** | 零构建原生 ES Modules + CSS 变量（对齐 `qnap-media-hub/web/`） | ~30–60 KB | 免前端构建，但在多 Bot 群聊与复杂卡片状态下维护成本高 | 【备选】 |

**界面与状态流规范**：遵循 `OpenMausBot` `DESIGN.md` 的 **"Calm by default"** 设计语言与 **Midnight / Daylight** 双主题语义 Token；采用三栏响应式布局——**左侧栏（260px）**（置顶 Bot 磁贴 / 私聊 / `#家庭中枢` 群聊 / 撤销账本与设置）+ **中间对话流**（角色色流式 Markdown 气泡 / 工具折叠胶囊 / 物理删除审批卡 / 提问卡 / 「已执行 · 撤销」回执条 / 支持 `steer` 插话输入框）+ **右侧 Bot 面板（320px）**（模型与权限切换 / 200 行记忆进度条与 `expectedHash` 在线编辑器 / 日记回滚）。全局唯一 `EventSource("/api/events")` 驱动 Signals Store，零轮询。

---

## 11. QPKG 部署规格、CI/CD 流水线与资源预算

### 11.1 插件形态、端口、鉴权与持久化目录

- **插件形态与 QTS App Center 集成**：作为 QNAP NAS 原生 `.qpkg` 插件（`QDK_BUILD_ARCH="arm_64"`）安装至 `/share/<DATA_VOL>/.qpkg/QnapAgent/`，在 `/etc/config/qpkg.conf` 注册 `QPKG_SERVICE_PROGRAM="QnapAgent.sh"`、`QPKG_WEBUI="/"`、`QPKG_WEB_PORT="8630"`；App Center 图标直达内置 Web 工作台，启停按钮直接调用 `QnapAgent.sh {start|stop|restart|status}`。
- **端口**：主 Web / API **`0.0.0.0:8630`**（邻接 `qnap-media-hub` `:8620`）；隔离 Webhook **`127.0.0.1:8631`**。
- **鉴权**：首次启动日志输出随机高强度配对码，绑定管理员密码后签发 HttpOnly SameSite Cookie，同时支持 Bearer Token。
- **目录布局**（`package_routines` 升级/重装绝不删除 `${QPKG_DIR}/data/`）：
  ```text
  /share/<DATA_VOL>/.qpkg/QnapAgent/
  ├── QnapAgent.sh            # BusyBox POSIX sh：强导出 HOME=${QPKG_DIR}/data 与 TMPDIR=${QPKG_DIR}/data/tmp
  ├── qnap-agent              # 全静态单二进制（含 rust-embed Preact 前端）
  └── data/                   # 0700 权限根目录
      ├── config.toml
      ├── vault.bin           # ChaCha20-Poly1305 加密凭据库 (0600)
      ├── db/{core.db, messages.db}
      ├── shared_memory/{ABOUT_ME.md, TEAM.md}
      ├── workspaces/<bot_id>/...
      ├── memory-journal/<bot_id>.ndjson
      ├── events/<thread_id>.ndjson
      ├── logs/               # 自动按日/大小轮转
      ├── updates/            # GitHub 自动更新下载缓存、升级助手与回滚备份（零 /tmp 写入）
      └── tmp/                # 彻底远离系统 /tmp RAM Disk
  ```

### 11.2 GitHub Actions 全自动构建流水线（沿用 `qnap-media-hub`）

- **Runner**：原生 **`ubuntu-24.04-arm`**（免 QEMU 模拟耗时）。
- **版本联动策略**：版本号严格采用标准三段式 `x.y.z`（`<= 10` 字符适配 QDK 尾标限制），由 `.github/scripts/resolve-version.sh` 统一解析（`workflow_dispatch` 手动入参 > `vx.y.z` Git Tag > 基于最新 `vx.y.z` Tag 按 Conventional Commits 语义递增：`feat` 升第二段 `x.(y+1).0`、`fix`/维护提交升第三段 `x.y.(z+1)`、`BREAKING CHANGE` 升第一段 `(x+1).0.0`），同时通过 `QNAP_AGENT_BUILD_VERSION`（`build.rs`）编译进 Rust 二进制并动态覆写打包暂存区 `qpkg.cfg` 的 `QPKG_VER`；推送 `main` 或 `vx.y.z` Tag 时自动发布 GitHub Release 并附带 `.qpkg` 与 `SHA256SUMS.txt`。
- **4 阶段流水线**：
  1. `verify`：前端 TS 检查与构建 + `sh -n QnapAgent.sh package_routines` + `cargo test --lib`；
  2. `build-web`：`node:22-alpine` + `pnpm build` 输出 `web/dist/`；
  3. `build-bin`：`rust:1.96-alpine`（含 `actions/cache@v4`）执行 `cargo build --release --locked --target aarch64-unknown-linux-musl`，并以 `file` 强断言 `ELF 64-bit LSB`、`ARM aarch64`、`statically linked`；
  4. `pack-qpkg`：`alpine:3.20` + 官方 QNAP `QDK2` (`qbuild`)，由 SVG 实时生成并校验 3 张 `GIF89a` 图标，Python 强断言 `.qpkg` 尾标 `QNAPQPKG  ` 并输出 `SHA256SUMS.txt`。

### 11.3 TS-428 资源预算

| 指标 | 目标预算 | 占 TS-428 可用内存比例 |
| :--- | :--- | :--- |
| 单二进制体积（含 Preact 前端） | **`~18–22 MB`**（stripped + thin LTO） | — |
| 空闲常驻内存（4 Bot + 长连接） | **`~25–35 MB RSS`** | **~2.5%–3.5%** |
| 3 Bot 群聊并发 + PT 检索峰值 | **`~55–75 MB RSS`** | **~5.5%–7.5%**（远低于 220 MB 低压保护线） |

---

## 12. 四阶段演进路线与验收门禁

| 阶段 | 交付范围 | 验收门禁 |
| :--- | :--- | :--- |
| **Phase 1（MVP）** | `ZeroClaw` 组合反腐层 + GitHub Actions QPKG 流水线 + 双 SQLite 库（防硬盘唤醒）+ `EventBus`/SSE + `PromptSplit` + `Full Access + Undo`（物理删除强制弹卡）+ 四层透明记忆（显式写入 / 200 行归档 / `expectedHash` / Journal Undo / 48h 简报）+ Preact 三栏 Web/PWA + **🧭 小智 / 🛠️ 小维 / 📂 小知** | 静态链接断言通过，体积 `<= 25 MB`；TS-428 安装后 `/tmp` 零写入、空闲 RSS `<= 35 MB`；跑通流式对话、工具胶囊、目录整理一键 Undo、物理删除强制弹卡挂起恢复及记忆冲突保护 |
| **Phase 2** | `qnap-media-hub` 补齐 `search` 与 `scan-path` 2 个薄接口；迁移 `person-agent` NexusPHP PT 解析与 Transmission RPC，上线 **🎬 小影** + `:8631` 回调（复用 `axum`）+ 同卷硬链接（带 Undo）+ Web/PWA 站内通知中心 | Web/PWA 求片 → 查缺集搜 PT 直发 Transmission → 下载完成秒级回调硬链接并触发 `qnap-media-hub` 刮削，站内通知“已入库”，原做种文件完好无损 |
| **Phase 3** | 启用 1.5s `Auto Room Router`、完整持久化 `Assignment` 跨 Bot 派单唤醒树（`waiting -> inbox -> resume` + `outward` 重启防重放）、Cron 定时巡检与站内告警、可选后台 Capture/Tidy（含防幻觉规则）与 `.md` 团队模板导入导出 | 群内发复合任务不 `@` 人可自动路由并协作交付；模拟重启验证已执行 `transmission_add` 的轮次绝不重复提交 |
| **Phase 4** | 激活 `DeviceRegistry` 与 `src/tools/bastion/`（WOL 唤醒、纯 Rust `russh` 运维、`rmcp` 动态挂载 Mac/PC 远程 MCP 工具） | 外网唤醒电脑 → 动态挂载远程 MCP 完活 → 审计账本与 `Safety Floor` 全链路可控 |
