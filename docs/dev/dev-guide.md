# QnapAgent 开发规范与工程红线

> **项目形态**：**QNAP NAS（QTS App Center）原生 `.qpkg` 插件**（非 Docker 容器、非通用桌面程序），面向 ARM64 QNAP 设备（以 TS-428 为硬件基准）。  
> **目标读者**：在本仓库执行研发、重构、排错与审查的工程师及 AI Coding Agent。  
> **配套文档**：[系统架构设计](../architecture/system-architecture.md) · [全量功能需求（PRD）](../requirements/2026-12-28-full-prd/full-prd.md) · [GEMINI.md](../../GEMINI.md) · [README.md](../../README.md)

---

## 1. 工具链与 TS-428 硬件红线

- **工具链与静态编译**：统一使用 Rust `edition = "2024"`、`rust-version = "1.96.0"`，目标平台为 `aarch64-unknown-linux-musl` 全静态单二进制（兼容 QTS 4.3.6 的 Linux 4.2.x 老内核与旧 `glibc`）。
- **`ZeroClaw` 组合与反腐层（ACL）**：
  - 仅按需引入 `zeroclaw-{providers, memory, security, runtime}`；严禁开启无关 IM 通道、Tauri 桌面 RPC、Postgres/MariaDB/Qdrant 或本地推理特性（本机隔离 Webhook 直接复用 `axum`）。
  - 所有 `zeroclaw_*` 上游类型必须通过 `src/adapters/` 下的薄 Trait（`LlmGateway`、`MemoryEngine`、`SandboxVault`、`ChannelAdapter`）隔离，禁止直接渗透进 `orchestrator/`、`tools/`、`routes/` 业务层。
- **TLS 与数据库铁律**：
  - 所有涉及 HTTPS 的依赖一律 `default-features = false` 并显式切换至 `rustls` + `ring`（如 `rustls-tls-webpki-roots-no-provider` / `__rustls-ring`），**严禁引入 `openssl-sys`**。
  - `rusqlite`（`0.40`）必须开启 `bundled`（内置 FTS5）+ WAL 模式，采用单写连接 + `spawn_blocking`（或专用 DB Actor 线程），并配置 `cache_size = -4096`、`journal_size_limit = 16777216` 与 `wal_autocheckpoint = 0`（仅在有写入时每 60s 执行 `PASSIVE` checkpoint，无写入零触盘以保护 NAS 机械硬盘休眠）。
- **QPKG 插件形态与生命周期红线**：
  - 交付产物是供 QTS **App Center** 安装/启停/升级的原生 `.qpkg` 插件包（脚本模板位于 `.github/qpkg/`：`qpkg.cfg`、`package_routines`、`shared/QnapAgent.sh`、`icon.svg`），运行时安装路径为 `/share/<DATA_VOL>/.qpkg/QnapAgent/`。
  - `QnapAgent.sh` 与 `package_routines` 必须严格遵循 QTS BusyBox POSIX `sh` 语法（通过 `sh -n` 校验）：通过 `/sbin/getcfg` 读取 `/etc/config/qpkg.conf` 启停状态与 `Install_Path`，强导出 `HOME=${QPKG_DIR}/data` 与 `TMPDIR=${QPKG_DIR}/data/tmp`，PID 文件落盘 `${QPKG_DIR}/data/tmp/qnap-agent.pid`；`stop` 先发 `SIGTERM` 等待优雅排空再兜底强杀。
  - **升级/重装零数据丢失**：`package_routines` 的预安装、安装后与卸载钩子严禁删除 `${QPKG_DIR}/data/`。
- **Web 与低内存并发约束**：
  - `axum 0.8` 路由参数统一使用 `{param}` 和 `/{*path}`，禁止 `:param`；SSE（`text/event-stream`）响应必须排除 gzip 压缩。
  - Tokio 运行时显式配置 `worker_threads(2)`；坚持 **1 Bot = 1 `tokio` 异步协程**，严禁按 Bot 拉起外部 CLI 子进程，严禁引入 Docker、JVM、Python、本地大模型、本地 ONNX Embedding 或无头 Chromium。
  - 内存低压保护阀读取 Linux 4.2 兼容的 `/proc/meminfo` 与 `/proc/loadavg`（禁用 `io_uring`、cgroup v2 PSI 与 `bubblewrap`）。
- **存储与跨插件隔离**：
  - **严禁**向 `/` 或 QTS `/tmp` RAM Disk 写入任何数据库、缓存、事件日志或临时文件，全部路径必须锚定 `${DATA_DIR}/`（守护脚本强制导出 `HOME` 与 `TMPDIR=${QPKG_DIR}/data/tmp`）。
  - **严禁**跨插件直接写其他 QPKG（如 `qnap-media-hub`）的 SQLite 数据库；本机跨插件联动一律走 `127.0.0.1` HTTP REST / JSON-RPC + Bearer Token。

## 2. 安全与权限执行细则（不可绕过）

- **默认 `Full Access + Undo`**：常规只读与可逆写操作（目录整理/重命名、下载下发、同卷硬链接归档、记忆与配置调整）默认直接执行不打断，但必须同步写入 `undo_ledger`（支持一键回滚）与 SHA-256 哈希链 `audit_log`。
- **三条硬红线（任何权限级别均不得跳过）**：
  1. **`Safety Floor` 与凭据隔离**：禁写 `/etc/config/*`（仅只读 `qpkg.conf`）、禁触 `/tmp`、禁读取/打印 `vault.bin`；文件工具一律通过 `cap-std`（`O_NOFOLLOW`）访问白名单目录防软链逃逸；密钥与 Cookie 采用 `ChaCha20-Poly1305` 加密存储（`zeroize` 用完即擦），LLM 与工具参数仅可见 `cred://<alias>` 句柄，日志与返回文本强制脱敏。
  2. **物理删除强制审批**：`fs_delete`、删除媒体源文件、清空下载并删本地数据等不可逆操作始终挂起 `ApprovalBroker`，等待用户通过内联卡片点击允许/拒绝（15 分钟超时自动拒绝）。
  3. **来源防伪标签**：非主人直发内容由宿主强制注入 `[From <who> · <what> · <authority>]` 并转义全角括号与同形异义字符；PT 网页、Webhook 与同伴 Bot 汇报强制标记为 `information only` 并 JSON 字符串化，严禁借用主人权限或批准高危操作。
- **敏感文件禁提交**：严禁向 Git 提交 `*.qpkg`、`*.db*`、`vault.bin`、明文密码、API Key、PT Cookie 或完整 Token，严禁在日志中打印完整凭据。

## 3. 前端与状态流约定

- `web/` 采用 **Preact 10 + `@preact/signals` + TypeScript + Vite + Tailwind CSS v4**，构建产物经 `rust-embed` 内嵌进单二进制（NAS 运行时零 Node 依赖）。
- 严格遵循 **HTTP Commands + 单条 `/api/events` SSE Reducer**（支持 `Last-Event-ID` 断线补帧），不引入多余轮询或多路 WebSocket。
- 界面遵循 *Calm by default* 原则，统一使用语义色彩 Token 支持 Midnight（深色）/ Daylight（浅色）双主题。

## 4. 本地研发、构建流水线、验证门禁与 Git 规范

- **本地研发与打包速查**：
  - 本地启动：`pnpm --dir web build && cargo run -- --data-dir ./data --port 8630`
  - **版本号与 GitHub Actions 联动规则**（严格三段式 `x.y.z`，杜绝多处手动同步漂移）：
    - 流水线 `.github/workflows/build-qpkg.yml` 通过 `.github/scripts/resolve-version.sh` 自动解析唯一三段式版本号（强校验 `^[0-9]+\.[0-9]+\.[0-9]+$` 且 `<= 10` 字符）并同时注入 Rust 编译期（`QNAP_AGENT_BUILD_VERSION` → `build.rs` → `APP_VERSION`，覆盖 `/health`、`/api/bootstrap`、Web 侧边栏、`--version` 与 `User-Agent`）以及暂存 `qpkg.cfg` 的 `QPKG_VER`：
      1. **正式发版**：推送三段式 `vx.y.z` Git Tag（如 `git tag v0.2.0 && git push origin v0.2.0`）→ 版本号自动取 `0.2.0`，并自动发布 GitHub Release 上传 `.qpkg` 与 `SHA256SUMS.txt`；
      2. **手动指定构建**：在 GitHub Actions 触发 `workflow_dispatch`，可填写精确三段式 `version`（如 `0.2.0`）或选择 `bump` 递增段（`auto` / `minor` / `patch` / `major`），自动发布对应 Release；
      3. **`main` 语义化持续发版 / PR 校验**：推送 `main` 基于最新 `vx.y.z` Tag 扫描 `latest_tag..HEAD` 的 Conventional Commits 自动递增——**含 `feat` 升级第二段（`x.(y+1).0`）、含 `fix` 或其他维护提交升级第三段（`x.y.(z+1)`）、含 `BREAKING CHANGE` / `!:` 升级第一段（`(x+1).0.0`）**，重跑已打 Tag 提交保持版本不变，并自动发布对应 GitHub Release；PR 仅构建验证不发 Release；
      4. **本地编译**：未设置 `QNAP_AGENT_BUILD_VERSION` 时自动回退为 `Cargo.toml` 的 `version`。
  - CI 自动打包：使用 GitHub Actions 原生 **`ubuntu-24.04-arm`** Runner：`node:22-alpine` 构建前端 → `rust:1.96-alpine` 静态编译 `aarch64-unknown-linux-musl` 并用 `file` 断言静态链接 → `alpine:3.20` + 官方 QNAP **QDK2 (`qbuild`)** 打包校验并生成 `SHA256SUMS.txt`（细节见[系统架构第 11 节](../architecture/system-architecture.md#11-qpkg-部署规格cicd-流水线与资源预算)）。
- **排错原则**：修改前先核实真实数据源、调用链与归属层，在根因层修复问题，严禁通过硬编码或兜底展示掩盖上游缺陷。
- **跨平台测试与 Linux CI 防坑规范**：
  - **集成测试禁止直接调用 `tempfile::tempdir()`**：Rust 编译 `tests/*.rs` 时，主库 `qnap_agent` **不启用** `cfg(test)`，因此 `AppConfig::new` 会执行生产级 `validate_data_dir_strict`（硬拦截 `/tmp` 与 `/private/tmp`）。macOS 下 `tempfile::tempdir()` 默认落在 `/var/folders/...` 会掩盖该问题，但 Linux CI（`ubuntu-24.04-arm`）默认落在 `/tmp/.tmp*` 必然失败。所有 `tests/*.rs` 以及涉及目录白名单/安全校验的测试，必须统一使用 `target/test-tmp`（先 `create_dir_all` 再 `tempfile::tempdir_in(&base)`）。
  - **本地模拟 Linux CI 门禁**：提交前优先使用 `TMPDIR=/tmp TZ=UTC cargo test --locked`，可一次性在 macOS 本地提前暴露 `/tmp` 路径误用、UTC 时区假设与 `Cargo.lock` 未同步问题。
- 代码落地后，提交前必须通过对应质量门禁：
  - Rust：`TMPDIR=/tmp TZ=UTC cargo test --locked`、`cargo build --release`（CI 须通过 `aarch64-unknown-linux-musl` 静态链接与零 `openssl-sys` 断言）；
  - 前端：`pnpm --dir web typecheck && pnpm --dir web build`；
  - QPKG 脚本：`sh -n` 语法校验（覆盖 `.github/qpkg/shared/QnapAgent.sh`、`package_routines`、`pack-qpkg.sh` 及 `.github/scripts/resolve-version.sh`）。
- 所有 Git 提交信息统一使用**英文 Conventional Commits**（如 `feat: ...`、`fix: ...`、`docs: ...`、`refactor: ...`、`chore: ...`）。

## 5. 文档管理与命名规范

- **文档目录布局**：全部项目文档统一存放在 `docs/`（[README.md](../../README.md) 仅放项目概览、快速开始与文档索引），禁止在仓库中创建零散临时 `.md` 文件：
  - `docs/architecture/`：系统分层架构、核心链路与技术选型决策（唯一真源：`system-architecture.md`）。
  - `docs/dev/`：通用工程约定、环境搭建、常用操作手册与验证门禁（本文档）。
  - `docs/requirements/`：功能需求、技术调研、设计方案、实现计划与验收记录。
- **需求目录命名**：每项功能或调研在 `docs/requirements/<requirement-dir>/` 下独立建目录，格式为 `YYYY-MM-DD-` + **最多 3 个全小写英文单词（kebab-case）**，禁止中文或非 ASCII 字符（允许常用缩写，如 `qpkg`、`api`、`mvp`、`pt`、`mcp`、`auth`）。
- **需求目录内文件命名**：省略重复日期前缀，使用全小写英文 kebab-case 且最多 3 词（不含扩展名），推荐语义后缀：`*-design.md`、`*-plan.md`、`*-api.md` / `*-contract.md`、`*-analysis.md`、`*-verify.md`。
- **资源与相对路径**：需求截图与静态资源随需求目录存放；文档内所有链接与资源引用一律使用**相对路径**（如 `./stage1-plan.md`、`../../architecture/system-architecture.md`），**严禁硬编码本机绝对路径**（`file:///` 或 `/Users/...`）。移动或重命名文档时须同步检查并修复受影响的相对链接。

## 6. 近期线上与实测问题复盘（工程防坑清单）

> 以下条目均来自真实 NAS 运行、外部站点联调与多 Bot 协作中暴露的缺陷，新增同类功能或修改相关链路时必须逐项核对，避免重复踩坑。

### 6.1 多 Bot 协作与 MCP 职责边界
- **等待模式（`reply="wait"`）严禁重复发言与信号量死锁**：`coordinate_bots` 默认等待队友返回时，被委派子回合必须同时设置 `acquire_slot = false`（防止父子协程互等 `MAX_CONCURRENT_TURNS` 槽位死锁）与 `suppress_chat_output = true`（保留 `turn.started`、`item.*`、`assignment.updated` 与安全审批卡事件以显示实时协作进度，但静默子 Bot 的 `content.delta` 流式气泡及独立 `Assistant`/`System` 聊天消息，仅写入 `Activity` 审计条目并由发起方主 Bot 统一汇总）；仅 `reply="none"` 单向移交模式由子 Bot 独立向用户输出完整回复。
- **权限与审批降级必须跨 Bot 传播**：`consult=true` 必须强制降级目标 Bot 为 `Authority::InfoOnly`；`Ask` 审批模式必须随委派链向下传递，严禁通过跨 Bot 委派或 Agent 建 Bot 绕过调用方的工具/目录/审批子集约束。
- **MCP 职责解耦与敏感载荷零泄露交接**：只读检索型 MCP（如 `builtin-pt-sites`）严禁越界直调下载器；跨 MCP/跨 Bot 移交含 passkey 的 `.torrent` 等敏感数据时，必须在宿主内存中暂存带 TTL 的不透明句柄（如 `pt-export://<uuid>`），绝不把明文 passkey 或带密钥的下载链接暴露给 LLM 或聊天流。
- **新增/重命名内置工具必须配幂等 Schema 迁移**：向默认工具集新增核心工具（如 `coordinate_bots`）或重命名既有工具（如 `pt_sites_export_to_transmission` → `pt_sites_torrent_info`）时，必须同步编写 SQLite Schema 迁移为已有活跃 Bot 自动升级 `allowed_tools_json`，不能只更新新建 Bot 默认值。

### 6.2 HTTP 接口、凭据与外部网络稳定性
- **Axum 0.8 无参/可选 Body POST 端点防 HTTP 400**：前端 `request()` 默认发送 `Content-Type: application/json`，后端若使用 `Option<Json<T>>` 解析空 body 会直接返回 `400 Bad Request`。对可选请求体端点统一使用 `axum::body::Bytes` 宽容解析，前端无参 POST 同步显式传 `{}`。
- **`vault.bin` 凭据别名与浏览器粘贴清洗**：Vault 别名严禁含冒号 `:` 等特殊字符，统一使用下划线（如 `pt_site_cookie_<site_id>`、`pt_proxy_node_secrets`）；浏览器多行粘贴的 Cookie/Token 必须自动清洗 `\r`/`\n`/`\t`、BOM、零宽字符、`Cookie:` 前缀并百分号编码非 ASCII 字节，Preact 输入框使用小写 `spellcheck={false}`（`spellCheck` 会触发 TS2322）。
- **Cloudflare CDN / 代理访问与流稳定性**：经 CDN 或代理访问外部站点时，按需禁用空闲连接池（`pool_max_idle_per_host(0)`）防半开连接重置；二进制下载强制 `Accept-Encoding: identity`，响应流读取中断时自动切 `identity` 重试 1 次；对外报错必须递归展开 `Error::source()` 错误链，禁止吞掉底层超时/TLS/DNS 原因。
- **Rust 异步与安全解析边界**：`scraper::Html`、`url::form_urlencoded::Serializer` 等非 `Send` 类型必须在独立词法块内于 `.await` 前释放；多字节中文切片禁止按字节下标硬切；Bencode 长度解析使用 `checked_add` 防整数溢出；SSE 流须先缓冲原始字节再按帧边界解码 UTF-8。

### 6.3 网页爬虫解析与数据模型健壮性
- **严禁用苛刻整串正则丢弃带后缀的网页数值**：PT 站点页面单元格常附带 `[使用]`、`（每小时 +x）` 等辅助文案（如 `12,345.6 [使用]`），或将数字放在 `<a href="mybonus.php">使用</a>: 12,345.6` 之后；解析应采取「特定链接/DOM 图标锚点优先 + 宽松前缀数值提取」策略。
- **按字段独立回退，而非全空才回退**：站点详情页与顶部状态栏（`#info_block` / `.statusbar`）往往各自承载不同字段（例如详情页做种栏是 AJAX 折叠按钮，真实做种数只在顶部状态栏 `arrowup` 图标旁）；必须对每个缺失字段独立从详情页与首页状态栏补齐。
- **语义态显式表达与防误抓**：
  - JSON 无法序列化 `f64::INFINITY`，当站点下载量为 0 展示 `Inf.` / `∞` 时，在保留 `ratio: Option<f64>` 兼容的同时须提供 `ratio_display: Some("∞")`，避免以 `null` 误报为「未返回」；
  - 图标旁数字提取（如 `↑` / `arrowup`）必须校验后缀单位，绝不能把 `↑ 6.00 GiB` 上传量误识别为做种数 `6`；
  - 促销标签仅从明确徽章/图标元素解析，禁止扫描标题或简介正文（避免把《Free Guy》等标题中的 `Free`/`50%`/`2x` 误判为优惠）。
