# QnapAgent（QNAP NAS 原生 `.qpkg` 插件）

> **项目定位**：本项目是运行在 **QNAP ARM64 NAS（QTS App Center）** 上的原生 `.qpkg` 插件（非 Docker 容器、非通用桌面程序），交付形态为 QDK2 打包的静态单二进制 `.qpkg` 安装包，安装目录固定为 `/share/<DATA_VOL>/.qpkg/QnapAgent/`。

真源索引：[系统架构](docs/architecture/system-architecture.md) · [开发规范与红线](docs/dev/dev-guide.md) · [需求目录](docs/requirements/) · [项目概览](README.md)

## 核心底线（细则见 `dev-guide.md`）

1. **QPKG 插件、版本号与静态编译**：交付物为 QNAP App Center 原生 `.qpkg` 插件（`.github/qpkg/{qpkg.cfg, package_routines, shared/QnapAgent.sh, icon.svg}` + QDK2），版本号严格采用标准三段式 `x.y.z` 并由 GitHub Actions（`.github/scripts/resolve-version.sh`）统一解析（手动 `workflow_dispatch` > Tag `vx.y.z` > 基于最新 `vx.y.z` Tag 按 Conventional Commits 语义递增：`feat` 升第二段且第三段归零、`fix`/维护提交升第三段、`BREAKING CHANGE` 升第一段），同步注入 `QNAP_AGENT_BUILD_VERSION`（`build.rs` → `APP_VERSION`）与 `QPKG_VER`；Rust `edition = "2024"` / `1.96.0` 静态编 `aarch64-unknown-linux-musl`；禁 `openssl-sys`（强制 `rustls + ring`）；`zeroclaw-*` 严控特性并经 `src/adapters/` 隔离。
2. **NAS 宿主与插件生命周期保护**：1 Bot = 1 `tokio` 协程（`worker_threads(2)`）；禁写 `/` 与 `/tmp`（全落 `${QPKG_DIR}/data/`，升级/重装绝不删除 `data/`）；`rusqlite` 开 `bundled`（内置 FTS5）+ `wal_autocheckpoint = 0`；禁跨插件直写他人 SQLite。
3. **安全不可绕过**：默认 `Full Access + Undo`；严守 `Safety Floor`、`cap-std` 沙箱、`vault.bin` 脱敏、物理删除必弹审批卡与 `[From ...]` 来源防伪；禁提交 `*.qpkg`、`*.db*`、`vault.bin` 及明文凭据。
4. **前端与路由**：`axum 0.8` 路由用 `{param}`/`/{*path}` 且 SSE 禁 gzip；`web/` 用 Preact + Signals + Tailwind v4 单流 SSE 并经 `rust-embed` 内嵌。
5. **交付质量**：根因层修复；`tests/*.rs` 禁直接用 `tempfile::tempdir()`（须落 `target/test-tmp` 防 Linux CI `/tmp` 拦截）；提交前必过 `TMPDIR=/tmp TZ=UTC cargo test --locked`、`cargo build --release`、`pnpm --dir web typecheck && pnpm --dir web build` 与 `sh -n`；Commit 用英文 Conventional Commits。
6. **文档约定**：文档归档 `docs/` 并按 `dev-guide.md` 命名，内部链接一律用相对路径。
