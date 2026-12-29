# QnapAgent（QNAP NAS 原生 `.qpkg` 插件）

**QnapAgent 是专为 QNAP ARM64 NAS（如 TS-428，2 GB 内存 / QTS 4.3.6+）打造的原生 `.qpkg` 插件**，直接通过 QNAP QTS **App Center** 安装、启停与覆盖升级（零 Docker / Container Station 依赖）。  
采用全静态链接 Rust 单二进制交付（含内嵌 Web/PWA 工作台），零宿主机 `glibc` / OpenSSL 依赖，兼顾极致低内存占用与日常 NAS 管家体验。

> **当前状态**：Stage 1（MVP 核心闭环 `v0.1.0-mvp`）已完成实现并通过本地全量构建与测试门禁。

## 能力亮点

- **多角色协作聊天**：1 个角色对应 1 个轻量异步协程，内置总协调（小智）、NAS 运维巡检（小维）、文件整理（小知），并在后续阶段扩展影音获取入库（小影，联动 `qnap-media-hub`）。
- **透明可控记忆**：四层 Markdown 记忆（全局偏好、共享台账、角色 200 行预算长期记忆、单会话笔记）配合跨会话工作简报，支持在线编辑与一键撤销。
- **低打扰安全兜底**：默认 `Full Access + Undo`（常规可逆操作直跑并支持一键回滚）；系统红线、来源防伪与物理删除强制审批卡始终不可绕过。
- **GitHub 原生自动更新**：支持定时检测 GitHub Release、侧边栏新版提醒、一键/空闲自动原地升级（强制 `SHA256SUMS.txt` + `QNAPQPKG` 尾标校验，升级前备份二进制并在启动健康检查失败时自动回滚），可选下载镜像、HTTP/SOCKS5 代理与加密 GitHub Token。
- **零公网暴露工作台**：内置三栏 Web / 手机 PWA 工作台（局域网直连，外网按需通过 Tailscale / WireGuard / 自建反向代理安全访问）。

## 基础使用（QNAP QTS 插件安装与管理）

### QNAP QTS App Center 安装与初始化

1. 在 QTS **App Center → 设置 → 常规** 中开启 **「允许安装没有有效数字签名的应用程序」**。
2. 校验下载的 `.qpkg` 安装包与 `SHA256SUMS.txt` 一致后，在 App Center 点击右上角 **手动安装** 上传 `.qpkg`。
3. 安装完成后可在 App Center 直接开启/停用插件，或点击插件图标访问 `http://<NAS-IP>:8630`；查看 `${QPKG_DIR}/data/logs/service.log` 获取首次启动随机配对码并完成管理员密码初始化。
4. **覆盖升级安全**：通过 App Center 安装新版本 `.qpkg` 时，`package_routines` 仅更新二进制与脚本，**完整保留 `${QPKG_DIR}/data/` 下的数据库、记忆与加密保险箱**。

### 插件默认端口、安装路径与运维命令

| 项目 | 默认值 | 说明 |
| :--- | :--- | :--- |
| 插件形态 | QNAP 原生 `.qpkg`（`arm_64`） | 通过 QTS App Center 管理，注册于 `/etc/config/qpkg.conf` |
| 插件安装目录 | `/share/<DATA_VOL>/.qpkg/QnapAgent/` | 包含 `qnap-agent` 单二进制、`QnapAgent.sh` 启停脚本与 `data/` |
| 主 Web / API 服务 | `0.0.0.0:8630` | 内嵌三栏聊天工作台与 API（App Center 图标直达入口） |
| 本机隔离 Webhook | `127.0.0.1:8631` | 仅限本机跨插件回调（Stage 2 启用，如 Transmission 完成通知） |
| 持久化数据目录 | `${QPKG_DIR}/data/` | 权限 `0700`，升级/重装绝不删除，保护系统 `/tmp` 内存盘 |
| 运行日志与 PID | `${QPKG_DIR}/data/logs/` & `data/tmp/` | `QnapAgent.sh` 强导出 `HOME`/`TMPDIR`，零 `/tmp` 写入 |

SSH 下手动管理插件服务（与 App Center 启停一致）：

```sh
/etc/init.d/QnapAgent.sh {start|stop|restart|status}
# 或使用实际安装路径：
/share/CACHEDEV1_DATA/.qpkg/QnapAgent/QnapAgent.sh status
```

### 版本号与发版方式

插件版本号严格采用标准三段式 **`x.y.z`**，由 GitHub Actions 构建流水线（`.github/workflows/build-qpkg.yml`）统一生成并同步写入二进制与 QPKG 清单（`QPKG_VER`），无需手工同步多处文件：

- **正式发版**：推送三段式 `vx.y.z` Git Tag（如 `git tag v0.2.0 && git push origin v0.2.0`），自动产出 `QPKG_VER=0.2.0` 的 `.qpkg` 并创建 GitHub Release（附 `SHA256SUMS.txt`）。
- **语义化自动发版**：推送 `main` 由 `.github/scripts/resolve-version.sh` 基于最新 `vx.y.z` Tag 与提交记录自动递增版本号并发布 GitHub Release（附 `.qpkg` 与 `SHA256SUMS.txt`）：
  - 包含新功能提交（`feat:` / `feat(scope):`）→ **升级第二段**（次版本 `MINOR + 1`，第三段归 `0`，如 `0.1.14 → 0.2.0`）；
  - 修复缺陷提交（`fix:` / `fix(scope):` 或其他维护提交）→ **升级第三段**（修订号 `PATCH + 1`，如 `0.2.0 → 0.2.1`）；
  - 破坏性变更（`<type>!:` 或正文含 `BREAKING CHANGE:`）→ **升级第一段**（主版本 `MAJOR + 1`，次/修订号归 `0`）；
  - 也可在 Actions 页面通过 `workflow_dispatch` 手动指定精确版本号 `x.y.z` 或强制指定递增段（`minor` / `patch` / `major`）。

### 本地开发与测试

```bash
pnpm --dir web build
cargo test
cargo run -- --data-dir ./data --port 8630
```

## 文档索引

- **系统架构、技术选型与演进路线**：[system-architecture.md](docs/architecture/system-architecture.md)
- **开发规范、红线与构建指南**：[dev-guide.md](docs/dev/dev-guide.md)
- **全量功能需求文档（PRD）**：[full-prd.md](docs/requirements/2026-12-28-full-prd/full-prd.md)
- **分阶段实施计划（共 3 阶段，Stage 1 起步）**：[stage1-plan.md](docs/requirements/2026-12-28-full-prd/stage1-plan.md)（完整索引见 PRD 第 5 节）
- **Agent 执行入口**：[GEMINI.md](GEMINI.md)
