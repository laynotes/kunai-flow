# KunAIFlow（鲲流）

> 轻量一体化 CI/CD、跨平台探针执行与 AI 测试交付平台

KunAIFlow 属于 Kun 系列：
- **KunAIProxy**：AI 流量入口（网关、模型管理、日志与计费），为 KunAIFlow 提供测试生成等模型能力。
- **KunTerminal**：提供 MCP 远端执行与 SSH 通道能力。
- **KunAIFlow**：聚焦构建、编排、跨平台探针执行、发布、测试与审计。

---

## 核心能力

- **可视化 DAG 与 YAML 双向编排**
  - 画布编辑器（Vue Flow）支持多 Job、`needs` 依赖分层、`matrix` 矩阵展开、条件表达式与 YAML 双向同步
  - 支持串行/并行步骤类型：`shell`、`upload`、`deploy`、`remote_action`、`ai_api_test`、`run_tests`、`api_test`、`health_check`、`ui_test`、`approval`
  - 支持手动参数触发、Cron 定时调度、Git Webhook（HMAC-SHA256 / GitLab Token）以及人工审批门禁
- **变量表达式与参数传递**
  - 统一支持 `${inputs.KEY}`、`${params.KEY}`、`${env.KEY}`、`${secrets.KEY}`、`${vars.KEY}`、`${branch}`（兼容旧写法 `${{ ... }}`）
  - 支持 bash 风格前缀/后缀截断、替换与子串切片（如 `${inputs.BRANCH#origin/}`、`${inputs.BRANCH##*/}`、`${inputs.BRANCH/old/new}`、`${inputs.BRANCH:0:3}`）
- **多执行目标**
  - 本机 Executor、Docker Executor、SSH 远端执行、SFTP/FTP 上传（远端目录不存在时自动逐级创建）
  - `KunTerminal MCP` 远端动作（`remote_action`）
  - 独立跨平台反向探针 **`kunai-agent`**（WebSocket 出站长连接，无需开放入站端口或 SSH 账号）
- **多版本工具链管理**
  - 支持 Java、Node、Maven、Rust、Go 多版本自动探测与自定义路径管理
  - 可按流水线或分支指定版本，运行前做 preflight 校验并注入 `PATH` / `JAVA_HOME`
- **构建观测与日志体验**
  - SSE 实时日志流推送、构建详情抽屉拆分 **「执行状态」 / 「执行日志」** 双 Tab
  - 日志按准备阶段 → 各步骤节点 → 收尾阶段以竖向时间线展示（默认仅展开首节点），支持关键字搜索自动展开、展开/折叠全部与一键复制
  - 每次执行自动打印脱敏后的 `[上下文]`（触发参数 / 环境变量）与 `[执行命令]`
  - 支持取消构建、全部重跑、从失败步骤重跑、制品 SHA-256 归档与鉴权下载
- **AI 测试与发布回滚**
  - OpenAPI 自动生成确定性 API 用例并落库（可审、可复跑），支持 Playwright UI 测试与健康探测
  - 支持多环境部署与一键回滚
- **安全与协作**
  - 多租户隔离、RBAC（`admin` / `member` / `viewer`）、AES-256-GCM 凭据加密（只写不回显、日志自动脱敏）
  - 全量操作审计落库、CSV 导出与 Webhook 告警通知

---

## 架构与目录结构

```text
Git / Webhook / Cron / Manual
          │
          ▼
  ┌──────────────────────────────────────────────────────────┐
  │       kunai-flow (Rust axum + PostgreSQL + Vue 3)        │
  │  API / DAG 调度 / SSE 日志 / 制品归档 / 审批 / 审计      │
  └──┬──────────┬──────────┬──────────┬──────────────────────┘
     │          │          │          │  WebSocket (反向出站)
     ▼          ▼          ▼          ▼
   本机      Docker     SSH/SFTP   kunai-agent (Linux/Win/macOS)
                        /FTP/MCP   ├── Shell / 工具链多版本切换
                                   └── 受控插件 (JSON-RPC / 脚本)
```

| 路径 | 说明 |
|---|---|
| `src/` | 服务端控制面（Rust `axum` + `sqlx` PostgreSQL + `tokio`） |
| `web/` | 前端控制台（Vue 3 + TypeScript + Vite + Naive UI + Vue Flow + Monaco） |
| `crates/kunai-agent-proto/` | 服务端与探针共享协议定义（消息体、安全模式、工具链与插件描述） |
| `crates/kunai-agent/` | 轻量独立跨平台探针可执行程序（`start` / `probe` / `init-plugin`） |
| `scripts/build-agent.sh` | 本地交叉编译五平台探针脚本（需 `zig` + `cargo-zigbuild`） |
| `.github/workflows/release.yml` | GitHub Actions 原生多平台构建与 Release 发布工作流 |

---

## 快速开始

### 方式一：下载预编译 Release（推荐）

前往 [GitHub Releases](https://github.com/laynotes/kunai-flow/releases) 下载对应平台产物：
- 服务端：`kunai-flow-<tag>-<platform>.tar.gz`（Windows 为 `.zip`），解压后自带可执行文件与 `web/dist/`
- 探针：`kunai-agent-<platform>`（Windows 为 `.exe`），单文件即可运行

准备好 PostgreSQL 后启动服务端：

```bash
export DATABASE_URL='postgres://postgres:密码@127.0.0.1:5432/kunaiflow'
export KUNAIFLOW_ADDR='0.0.0.0:8090'
export KUNAIFLOW_WEB_DIR='./web/dist'
./kunai-flow
```

### 方式二：从源码编译运行

前置依赖：Node.js 22+、Rust stable、PostgreSQL。

```bash
# 1. 构建前端（后端默认托管 web/dist）
cd web && npm ci && npm run build && cd ..

# 2. 编译服务端（与探针）
cargo build --release -p kunai-flow -p kunai-agent

# 3. 启动控制面（默认监听 http://127.0.0.1:8090）
DATABASE_URL='postgres://postgres:密码@127.0.0.1:5432/kunaiflow' ./target/release/kunai-flow
```

默认管理员账号：`admin` / `kunaiflow123`（首次启动自动播种，可通过环境变量 `KUNAIFLOW_ADMIN_PASSWORD` 覆盖，登录后可修改密码）。

---

## 环境变量说明

| 变量 | 默认值 | 说明 |
|---|---|---|
| `DATABASE_URL` | `postgres://postgres@127.0.0.1:5432/kunaiflow` | PostgreSQL 连接串 |
| `KUNAIFLOW_ADDR` | `127.0.0.1:8090` | HTTP / WebSocket 监听地址 |
| `KUNAIFLOW_DATA_DIR` | `~/.kunai-flow` | 加密密钥、构建工作区、制品与测试证据目录 |
| `KUNAIFLOW_WEB_DIR` | `web/dist` | 前端静态资源目录 |
| `KUNAIFLOW_PUBLIC_URL` | 空 | 控制面外部访问地址（用于生成探针接入命令等） |
| `KUNAIFLOW_MAX_CONCURRENT_BUILDS` | `4` | 最大并发构建数 |
| `KUNAIFLOW_ADMIN_PASSWORD` | `kunaiflow123` | 首次启动初始化 `admin` 账号密码 |
| `KUNAIPROXY_URL` | `http://127.0.0.1:18888` | KunAIProxy 网关地址 |
| `KUNAIPROXY_API_KEY` | 空 | 模型网关 API Key（支持 `cred:<凭据ID>` 引用库内加密凭据） |
| `KUNAIPROXY_MODEL` | 空 | 模型名称（留空自动取 `/v1/models` 首个模型） |
| `KUNTERMINAL_MCP_BIN` | macOS 默认桌面路径 / `KunTerminal` | MCP stdio 程序路径（不存在时远端任务明确报错） |
| `KUNTERMINAL_MCP_ARGS` | `["--mcp-stdio"]` | JSON 数组格式启动参数 |

---

## 跨平台探针（`kunai-agent`）与插件机制

适用于无 SSH 账号、内网隔离机或 Windows 构建机：由目标机主动发起 WebSocket 出站长连接至控制面 `/api/agent/ws`。

### 常用命令

```bash
# 首次接入并启动（在「服务器与探针 → 探针节点」生成接入 Token）
./kunai-agent start \
  --server http://192.168.1.10:8090 \
  --enroll-token <ENROLL_TOKEN> \
  --name build-mac-01 \
  --labels macos,arm64 \
  --security-mode full

# 查看本机探测到的系统信息、Shell、多版本工具链与已加载插件（JSON）
./kunai-agent probe --plugins-dir ./plugins

# 一键生成受控插件骨架（含 plugin.json 与入口脚本 SHA-256）
./kunai-agent init-plugin my-deploy --dir ./plugins
```

### 安全模式与插件校验

- `full`：允许执行 Shell 命令与受控插件动作。
- `plugin_only`：**由目标机本地 `agent.toml` 锁定**，彻底拒绝任意 Shell 执行，仅允许调用本地插件目录中的白名单动作。
- 开启 `--verify-plugin-sha256` 后，启动与重探时强校验插件入口脚本 SHA-256，防止本地脚本被篡改。
- 插件同时支持 stdio JSON-RPC 2.0 与普通脚本（通过 `KF_ACTION`、`KF_PARAM_*` 环境变量传参）。

### 本地五平台探针交叉编译

安装 `zig` 与 `cargo-zigbuild` 后可直接运行：

```bash
./scripts/build-agent.sh
```

产物输出至 `dist/agent/` 并自动生成 `SHA256SUMS.txt`。

---

## 多平台打包与发布（GitHub Actions）

[`.github/workflows/release.yml`](.github/workflows/release.yml) 在推送 `v*` 标签时自动构建并发布 GitHub Release（也支持 `workflow_dispatch` 手动触发）：Windows/macOS 采用原生编译，Linux 采用 **musl 静态编译**（不依赖系统 glibc，兼容 CentOS 7 / glibc 2.17+）：

| 平台 | Runner | 服务端产物 | 探针产物 |
|---|---|---|---|
| `linux-amd64` | `ubuntu-22.04` | `kunai-flow-<tag>-linux-amd64.tar.gz` | `kunai-agent-linux-amd64` |
| `linux-arm64` | `ubuntu-22.04-arm` | `kunai-flow-<tag>-linux-arm64.tar.gz` | `kunai-agent-linux-arm64` |
| `windows-amd64` | `windows-latest` | `kunai-flow-<tag>-windows-amd64.zip` | `kunai-agent-windows-amd64.exe` |
| `darwin-arm64` | `macos-latest` | `kunai-flow-<tag>-darwin-arm64.tar.gz` | `kunai-agent-darwin-arm64` |
| `darwin-amd64` | `macos-15-intel` | `kunai-flow-<tag>-darwin-amd64.tar.gz` | `kunai-agent-darwin-amd64` |

所有平台构建完成后会自动汇总生成 `SHA256SUMS.txt` 并上传至对应 Tag 的 Release 页面。
