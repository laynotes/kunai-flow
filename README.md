# KunAIFlow（鲲流）

> AI + 自动化打包 + 发布 + 测试 + 监控一体化平台

创建日期：2026-12-27 · 状态：产品设想 / MVP 范围已定，尚未开工

---

## 1. 定位与家族关系

KunAIFlow 属于 Kun 系列，与 [KunAIProxy](../KunAIProxy) 天然互通：

- **KunAIProxy** = AI 流量入口（网关、模型与插件管理、日志与计费）
- **KunAIFlow** = AI 交付流水线（构建、测试、发布、监控）

KunAIFlow 可直接调用 KunAIProxy 获取模型能力，用于 AI 测试用例生成、失败归因与修复建议。

**命名与占用核查（2026-12-27）**：

| 渠道 | 结果 |
|---|---|
| GitHub 仓库 / 组织名 | `kunai-flow`、`kunaiflow` 均未占用；`kunai` 已占用 |
| crates.io | `kunai-flow`、`kunaiflow` 不存在 |
| npm / PyPI / Docker Hub | 未占用 |
| 域名 | `kunai-flow.com`、`kunaiflow.com`、`kunai-flow.io`、`kunaiflow.io` 注册局 whois 均显示未注册 |
| `.dev` 域名 / 商标 | 未核实 |

工程命名建议：`kunai-flow`（组织/CLI）、`kunai-flow` crate、`KUNAIFLOW_*` 环境变量、`~/.kunai-flow/`。

---

## 2. 核心判断

**不兼容 Jenkins / Jenkinsfile / Groovy。** Jenkins 真正需要的能力是：流水线定义、触发、执行器、日志与构建历史、凭据、制品。自研轻量调度器即可，不必迁就 Jenkins 的插件生态与节点协议。

AI 的定位是**生成可复现的测试资产 + 失败归因**，不是每次构建临时让模型"猜怎么测"。AI 产出必须落库为确定性用例文件，人可审、可复跑。

默认技术栈（可换）：Go 单二进制控制面 + 独立 Runner 容器 + React Web + PostgreSQL + 本地/对象存储存日志与制品。

---

## 3. 架构

```
Git/Webhook ──▶ Control Plane (API / 调度 / 状态机 / SSE 日志)
                      │  下发任务              ▲ 上报日志、状态、测试结果
                      ▼                        │
                   Runner (Docker 隔离执行 shell 步骤)
                      │
        ┌─────────────┼──────────────┬──────────────┐
     构建打包      AI 生成/执行测试    部署脚本      健康探测 + 指标接入
     产物入库       (OpenAPI→API用例)  (测试环境)    (状态写回)
```

- **控制面单进程**：任务编排、构建状态机、Webhook 签名校验、实时日志推送。
- **Runner 独立**：可跑在开发机或 CI 机，拉任务、容器隔离执行、只回传结果，不持有凭据明文。
- **AI 层**：接 LLM 网关 + Playwright / HTTP 执行器；生成物落库为可复现用例。

---

## 4. 数据模型（核心表）

| 表 | 关键字段 |
|---|---|
| `project` | id, name, repo_url, default_branch |
| `pipeline` | id, project_id, trigger(webhook/manual), steps_json, env_id |
| `credential` | id, project_id, type, **加密密文**（只写不回显） |
| `build` | id, pipeline_id, commit_sha, status, trigger_by, started/finished_at |
| `build_log` | build_id, seq, ts, stream(stdout/stderr), line |
| `artifact` | id, build_id, name, path, size, sha256 |
| `test_run` / `test_result` | kind(api/ui), status, duration_ms, error, ai_generated, evidence_path |
| `environment` | id, project_id, name, type(test/staging/prod), config_json |
| `deployment` | id, build_id, environment_id, status, rollback_of |
| `metric` | ts, service, name, value, labels（或直连 Prometheus） |

---

## 5. MVP 最小闭环（P0）

唯一一条端到端链路：

**Git push → Webhook → 拉代码 → 构建打包 → AI 按 OpenAPI 生成并执行 API 测试 → 部署到测试环境 → 健康检查 → UI 看实时日志 / 测试报告 / 部署状态，失败一键回滚**

约束：单 Runner、单环境、步骤串行、日志同步流。

### MVP 明确不做

Jenkinsfile/Groovy 兼容 · K8s Operator · 多租户 RBAC · 分布式弹性 Agent · AI 自动生成并自愈 UI 用例 · 灰度/金丝雀 · 自建监控栈（先接 Prometheus）· 制品仓库（先存文件 + sha256）

---

## 6. 分阶段路线图

| 阶段 | 内容 |
|---|---|
| **P0 MVP** | 上述单链路；流水线 CRUD、手动/Webhook 触发、构建历史与日志、制品、API 测试、部署 + 回滚、健康探测 |
| **P1** | 参数化构建、凭据与环境变量管理、失败重跑、**UI 自动化**（Playwright 脚本 + 截图/录屏证据）、告警推送（Webhook/邮件） |
| **P2** | 多环境发布策略（蓝绿/灰度）、监控指标面板与告警规则、**AI 失败归因**（日志聚类 + 根因/修复建议） |
| **P3** | 需求 → 测试用例 → 修复建议闭环、多 Runner 并发、审计与权限体系 |

---

## 7. 必须守住的边界

- **安全**：Webhook 签名校验、凭据加密且绝不回显、Runner 容器隔离；不把宿主机 Docker socket 暴露给不可信构建。
- **AI 不可信**：生成物先落库为可复现用例，不因 AI 判断自动发布；AI 只提建议，不直接改生产。
- **监控别重造**：MVP 只做部署后健康探测 + 已有 Prometheus/Grafana 接入视图。

---

## 8. 下一步

1. 将 P0 细化为可执行规格：API 列表、步骤 DSL、状态机、数据库 DDL、Runner 协议。
2. 起 P0 骨架代码，跑通第一条链路（新目录，不改动 KunAIProxy）。

---

## 9. 一期 + 二期实现说明（当前进度）

技术栈：**Vue 3 + TS + Naive UI**（`web/`） + **Rust axum**（`src/`） + **PostgreSQL**（`sqlx` 原生 PgPool）。独立进程运行，不改动 KunAIProxy / KunTerminal 本地 GUI。

已实现并验证：
- 登录、角色 RBAC（admin / member / viewer）、多租户隔离与切换、成员管理、全量审计落库与 CSV 导出
- 项目与流水线 CRUD（串行步骤 DSL：shell / deploy / remote_action / ai_api_test / run_tests / health_check / ui_test）
- 本机 Executor（子进程流式日志 + SSE 实时推送）、Docker Executor（无 docker 时明确失败）、MCP Executor（stdio JSON-RPC 客户端，未接入时明确报错不伪造结果）
- 环境插件 preflight：JDK 8/11/17/21、Node 22/24、Maven 3.9（兼容 3.8），版本不符直接拦截
- 参数化构建、手动/Webhook（HMAC-SHA256 / GitLab Token 校验）触发、取消、全部重跑 / 从失败步骤重跑
- AI OpenAPI 用例生成（调 KunAIProxy，结果落库可审可复跑）+ 确定性 HTTP 执行器 + Playwright UI 测试入口
- 制品归档 sha256 与鉴权下载、AES-256-GCM 凭据加密（只写不回显、日志自动脱敏）、审批门禁、一键回滚、Webhook 告警投递

### 启动

```bash
# 1. 构建前端（Rust 后端会从 web/dist 直接托管页面）
cd web && npm install && npm run build && cd ..

# 2. 编译并启动后端（默认 http://127.0.0.1:8090）
cargo build
./target/debug/kunai-flow
```

默认账号：`admin` / `kunaiflow123`（首次启动种子，可用环境变量 `KUNAIFLOW_ADMIN_PASSWORD` 覆盖，登录后可修改密码）。

### 环境变量（数据库、MCP 后续接入时改这里即可）

| 变量 | 默认值 | 说明 |
|---|---|---|
| `DATABASE_URL` | `postgres://postgres@127.0.0.1:5432/kunaiflow` | PostgreSQL 连接串；走 SSH/KunTerminal 隧道时填 `postgres://kun:密码@127.0.0.1:5432/kunaiflow` |
| `KUNAIFLOW_DATA_DIR` | `~/.kunai-flow` | 本地库文件、加密密钥、工作区、制品与证据目录 |
| `KUNAIFLOW_ADDR` | `127.0.0.1:8090` | 监听地址 |
| `KUNTERMINAL_MCP_BIN` | `/Applications/KunTerminal.app/Contents/MacOS/KunTerminal` | MCP stdio 程序路径；设为空/不存在路径时远端任务明确报错，不连接本机桌面端 |
| `KUNTERMINAL_MCP_ARGS` | `["--mcp-stdio"]` | JSON 数组格式参数 |
| `KUNAIPROXY_URL` | `http://127.0.0.1:18888` | KunAIProxy 网关地址 |
| `KUNAIPROXY_API_KEY` | 空 | 虚拟 API Key（支持写 `cred:<凭据ID>` 引用库内加密凭据） |
| `KUNAIPROXY_MODEL` | 空 | 模型名；留空自动取 `/v1/models` 第一个模型 |
| `KUNAIFLOW_MAX_CONCURRENT_BUILDS` | `4` | 并发构建上限 |
