# KunAIFlow（鲲流）

> 轻量一体化 CI/CD、跨平台探针执行、AI 辅助交付与持续监控平台

KunAIFlow 属于 Kun 系列：
- **KunAIProxy**：AI 流量入口（网关、模型管理、日志与计费），为 KunAIFlow 提供模型能力。
- **KunTerminal**：提供 MCP 远端执行与 SSH 通道能力。
- **KunAIFlow**：聚焦构建、编排、跨平台探针执行、AI 工作流生成与诊断、发布自动回滚、持续监控与审计。

---

## 核心能力

- **可视化 DAG 与 YAML 双向编排**
  - 画布编辑器（Vue Flow）支持多 Job、`needs` 依赖分层、`matrix` 矩阵展开、条件表达式与 YAML 双向同步（按需裁剪 Monaco YAML/Shell 编辑器）
  - 支持串行/并行步骤类型：`shell`、`upload`、`deploy`、`remote_action`、`ai_api_test`、`run_tests`、`api_test`、`health_check`、`ui_test`、`approval`
  - 支持手动参数触发、Cron 定时调度、**多平台 Git Webhook**（GitHub HMAC-SHA256 / GitLab Token / Gitee Token 与时间戳加签 / Gitea & GitCode 签名）及 **分支/Tag 通配与排除过滤**（如 `main, release/*, tag:v*, !wip/*`）
  - 支持 **并发控制锁**（`allow` / `cancel_previous` 取消同分支旧运行 / `queue_exclusive` 互斥排队）与自定义并发分组
- **变量表达式与参数传递**
  - 统一支持 `${inputs.KEY}`、`${params.KEY}`、`${env.KEY}`、`${secrets.KEY}`、`${vars.KEY}`、`${branch}`（兼容旧写法 `${{ ... }}`）
  - 支持 bash 风格前缀/后缀截断、替换与子串切片（如 `${inputs.BRANCH#origin/}`、`${inputs.BRANCH##*/}`、`${inputs.BRANCH/old/new}`、`${inputs.BRANCH:0:3}`）
- **AI 与 MCP 中心**
  - 支持多 OpenAI-Compatible 模型提供商与管理员本地 CLI 探测，内置 **AI 工作流对话助手**
  - 支持构建失败 **「一键 AI 根因诊断」**（结构化分类、根因摘要与修复建议，结果缓存落库）
  - 对外暴露 **Streamable HTTP MCP Server**（`/mcp`，支持只读 / 标准策略与项目授权范围，提供 `list_projects`、`list_pipelines`、`get_pipeline_yaml`、`dry_run_workflow`、`list_runs`、`get_run`、`get_build_logs`、`list_servers`、`list_agents`、`list_monitors`、`diagnose_build`，标准策略额外开放 `trigger_pipeline`、`check_monitor`）
  - 统一 **AI / MCP 调用链路追踪**（Trace 时间线、脱敏详情与保留清理）
- **多执行目标与轻量主机指标**
  - 本机 Executor、Docker Executor、SSH 远端执行、SFTP/FTP 上传（远端目录不存在时自动逐级创建）
  - `KunTerminal MCP` 远端动作（`remote_action`）
  - 独立跨平台反向探针 **`kunai-agent`**（WebSocket 出站长连接，无需开放入站端口或 SSH 账号），心跳附带 Linux / macOS / Windows 轻量主机指标（CPU / 内存 / 磁盘 / 1m 负载 / 运行时长）
- **多版本工具链管理**
  - 支持 Java、Node、Maven、Rust、Go 多版本自动探测与自定义路径管理
  - 可按流水线或分支指定版本，运行前做 preflight 校验并注入 `PATH` / `JAVA_HOME`
- **发布、持续监控与多通道告警**
  - 多环境矩阵部署、人工审批、一键回滚 Diff，支持 **部署观察期健康探测与失败自动回滚**（无死锁、防回滚循环、重启中断自动收敛）
  - 内置 **HTTP(S) / TCP 持续拨测监控**（迷你趋势柱、24h SLA、平均 / P95 耗时、状态跃迁告警，支持从部署环境一键加入拨测）
  - **五通道告警通知**：飞书交互式卡片（可选 HMAC 签名）、钉钉 Markdown（可选加签 URL）、企业微信 Markdown、邮件 SMTP（纯 Rustls TLS，HTML 卡片）、通用 Webhook（HMAC 签名）
  - 构建、日志、制品、告警投递与调度历史 **自动化保留清理策略**（保护活跃构建与最新成功部署回滚目标）
- **安全与协作**
  - 多租户隔离、RBAC（`admin` / `member` / `viewer`）、AES-256-GCM 凭据/密钥加密（只写不回显、日志自动脱敏）
  - CORS 白名单（`KUNAIFLOW_CORS_ORIGINS`）、登录失败防爆破限流、初始默认密码提醒、60s 短时流式/下载票据（避免长效 Token 出现在 URL）
  - 全量操作审计落库与 CSV 导出

---

## 架构与目录结构

```text
Git / Webhook / Cron / Manual / MCP (/mcp)
                │
                ▼
  ┌────────────────────────────────────────────────────────────────┐
  │          kunai-flow (Rust axum + PostgreSQL + Vue 3)           │
  │  src/api  ·  src/pipeline  ·  src/ai  ·  src/ops  ·  src/infra │
  └──┬──────────┬──────────┬──────────┬────────────────────────────┘
     │          │          │          │  WebSocket (反向出站 + 主机指标)
     ▼          ▼          ▼          ▼
   本机      Docker     SSH/SFTP   kunai-agent (Linux/Win/macOS)
                        /FTP/MCP   ├── Shell / 工具链多版本切换
                                   └── 受控插件 (JSON-RPC / 脚本)
```

| 路径 | 说明 |
|---|---|
| `src/main.rs` | 入口启动、CORS 白名单、调度与重启中断恢复 |
| `src/infra/` | 基础设施：`auth`、`config`、`crypto`、`db`、`error`、`state`（含限流与短时票据） |
| `src/pipeline/` | 编排与执行：`dag`、`workflow`、`source_cache`、`toolchain`、`engine/{mod,deploy,qa_tests}` |
| `src/remote/` | 远端通道：`agent`、`git_auth`、`mcp`、`shell`、`ssh`、`upload` |
| `src/ai/` | AI 与 MCP：`mod`（模型配置/客户端）、`local_cli`、`assistant`、`diagnosis`、`call_logs`、`mcp_server` |
| `src/ops/` | 运维保障：`monitor`、`notify`（五通道含 SMTP）、`retention`、`scheduler` |
| `src/api/` | HTTP 路由层：`mod`、`auth_team`、`projects_pipelines`、`builds_runs`、`deployments_qa`、`infra_audit` |
| `web/src/` | 前端控制台（Vue 3 + TypeScript + Vite + Naive UI + Vue Flow + 裁剪版 Monaco），组件按 `components/{common,ai,flow}/` 分层 |
| `crates/kunai-agent-proto/` | 服务端与探针共享协议定义（消息体、主机指标、安全模式、工具链与插件描述） |
| `crates/kunai-agent/` | 轻量独立跨平台探针可执行程序（`start` / `probe` / `init-plugin` / `metrics`） |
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

默认管理员账号：`admin` / `kunaiflow123`（首次启动自动播种，可通过环境变量 `KUNAIFLOW_ADMIN_PASSWORD` 覆盖；使用默认密码登录时顶栏会提示修改）。

---

## 环境变量说明

| 变量 | 默认值 | 说明 |
|---|---|---|
| `DATABASE_URL` | `postgres://postgres@127.0.0.1:5432/kunaiflow` | PostgreSQL 连接串 |
| `KUNAIFLOW_ADDR` | `127.0.0.1:8090` | HTTP / WebSocket 监听地址 |
| `KUNAIFLOW_DATA_DIR` | `~/.kunai-flow` | 加密密钥、构建工作区、制品与测试证据目录 |
| `KUNAIFLOW_WEB_DIR` | `web/dist` | 前端静态资源目录 |
| `KUNAIFLOW_PUBLIC_URL` | 空 | 控制面外部访问地址（用于生成探针接入命令与 CORS 放行） |
| `KUNAIFLOW_CORS_ORIGINS` | 空 | 逗号分隔的额外 CORS 允许来源（默认仅放行本机回环与 `PUBLIC_URL`，设为 `*` 放行全部） |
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
