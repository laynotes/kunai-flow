<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { useDialog, useMessage } from 'naive-ui'
import {
  ArrowLeft,
  ArrowRight,
  ChevronDown,
  ChevronRight,
  Clock,
  Copy,
  RefreshCw,
  Search,
  Settings2,
  Trash2,
} from 'lucide-vue-next'
import { api, errMsg } from '@/api'
import { confirmDialog } from '@/confirm'
import { toLocal } from '@/time'

export interface CallLogItem {
  id: string
  kind: 'ai' | 'mcp'
  trace_id: string
  parent_id: string
  seq: number
  direction: string
  client: string
  actor: string
  target: string
  action: string
  model: string
  transport: string
  status: 'success' | 'failure' | 'denied' | 'timeout' | 'cancelled'
  duration_ms: number
  input_tokens: number
  output_tokens: number
  summary: string
  request_detail: string
  response_detail: string
  ref_run_id: string
  created_at: string
}

const props = defineProps<{
  initialKind?: 'ai' | 'mcp'
  initialTraceId?: string
}>()

const emit = defineEmits<{
  (e: 'clear-trace'): void
}>()

const router = useRouter()
const message = useMessage()
const dialog = useDialog()

const kind = ref<'ai' | 'mcp'>(props.initialKind === 'mcp' ? 'mcp' : 'ai')
const loading = ref(false)
const items = ref<CallLogItem[]>([])
const total = ref(0)
const page = ref(1)
const pageSize = ref(30)
const aiCount = ref(0)
const mcpCount = ref(0)
const targets = ref<string[]>([])
const isAdmin = ref(false)

const filterQ = ref('')
const filterTarget = ref<string | null>(null)
const filterStatus = ref<string | null>(null)

const expandedIds = reactive<Record<string, boolean>>({})

const policy = reactive({ retention_days: 30, max_entries: 5000 })
const policyDraft = reactive({ retention_days: 30, max_entries: 5000 })
const showPolicyEdit = ref(false)
const savingPolicy = ref(false)

// 单通道链路追踪时间轴状态
const traceView = reactive({
  active: false,
  loading: false,
  kind: 'ai' as 'ai' | 'mcp',
  traceId: '',
  totalDurationMs: 0,
  stepCount: 0,
  statusCounts: {} as Record<string, number>,
  steps: [] as CallLogItem[],
})
const traceExpanded = reactive<Record<string, boolean>>({})

const STATUS_META: Record<string, { label: string; cls: string }> = {
  success: { label: '成功', cls: 'st-ok' },
  failure: { label: '失败', cls: 'st-err' },
  denied: { label: '已拒绝', cls: 'st-deny' },
  timeout: { label: '超时', cls: 'st-warn' },
  cancelled: { label: '已取消', cls: 'st-muted' },
}

const statusOptions = [
  { label: '成功', value: 'success' },
  { label: '失败', value: 'failure' },
  { label: '已拒绝', value: 'denied' },
  { label: '超时', value: 'timeout' },
  { label: '已取消', value: 'cancelled' },
]

const targetOptions = computed(() => targets.value.map(t => ({ label: t, value: t })))

let searchTimer: number | undefined
function onSearchInput() {
  if (searchTimer) window.clearTimeout(searchTimer)
  searchTimer = window.setTimeout(() => {
    page.value = 1
    loadLogs()
  }, 240)
}

async function loadLogs() {
  loading.value = true
  try {
    const res = await api.get('/call-logs', {
      kind: kind.value,
      q: filterQ.value.trim() || undefined,
      status: filterStatus.value || undefined,
      target: filterTarget.value || undefined,
      page: page.value,
      page_size: pageSize.value,
    })
    items.value = Array.isArray(res?.items) ? res.items : []
    total.value = Number(res?.total || 0)
    aiCount.value = Number(res?.ai_count || 0)
    mcpCount.value = Number(res?.mcp_count || 0)
    targets.value = Array.isArray(res?.targets) ? res.targets : []
    isAdmin.value = !!res?.is_admin
    if (res?.policy) {
      policy.retention_days = Number(res.policy.retention_days || 30)
      policy.max_entries = Number(res.policy.max_entries || 5000)
      if (!showPolicyEdit.value) {
        policyDraft.retention_days = policy.retention_days
        policyDraft.max_entries = policy.max_entries
      }
    }
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    loading.value = false
  }
}

async function openTrace(traceKind: 'ai' | 'mcp', traceId: string) {
  if (!traceId) return
  traceView.active = true
  traceView.loading = true
  traceView.kind = traceKind
  traceView.traceId = traceId
  kind.value = traceKind
  try {
    const res = await api.get(`/call-logs/trace/${traceKind}/${encodeURIComponent(traceId)}`)
    traceView.totalDurationMs = Number(res?.total_duration_ms || 0)
    traceView.stepCount = Number(res?.step_count || 0)
    traceView.statusCounts = res?.status_counts || {}
    traceView.steps = Array.isArray(res?.steps) ? res.steps : []
    Object.keys(traceExpanded).forEach(k => delete traceExpanded[k])
    if (traceView.steps.length === 1) {
      traceExpanded[traceView.steps[0].id] = true
    } else {
      const failStep = traceView.steps.find(s => s.status !== 'success')
      if (failStep) traceExpanded[failStep.id] = true
    }
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    traceView.loading = false
  }
}

function backToList() {
  traceView.active = false
  emit('clear-trace')
  loadLogs()
}

function switchChannel(next: 'ai' | 'mcp') {
  if (kind.value === next) return
  kind.value = next
  filterTarget.value = null
  page.value = 1
  loadLogs()
}

async function savePolicy() {
  if (!isAdmin.value) return
  savingPolicy.value = true
  try {
    const res = await api.put('/call-logs/policy', {
      retention_days: Math.round(policyDraft.retention_days),
      max_entries: Math.round(policyDraft.max_entries),
    })
    policy.retention_days = Number(res?.retention_days || policyDraft.retention_days)
    policy.max_entries = Number(res?.max_entries || policyDraft.max_entries)
    showPolicyEdit.value = false
    message.success('日志保留策略已更新并执行清理')
    loadLogs()
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    savingPolicy.value = false
  }
}

async function clearCurrentChannel() {
  if (!isAdmin.value) return
  const label = kind.value === 'ai' ? 'AI 调用日志' : 'MCP 调用日志'
  const ok = await confirmDialog(dialog, {
    title: `清空${label}`,
    content: `确定永久清空当前团队的全部${label}？此操作不可撤销。`,
    positiveText: '清空',
    negativeText: '取消',
  })
  if (!ok) return
  try {
    const res = await api.del(`/call-logs?kind=${kind.value}`)
    message.success(`已清空 ${res?.deleted ?? 0} 条记录`)
    page.value = 1
    loadLogs()
  } catch (e) {
    message.error(errMsg(e))
  }
}

async function copyText(text: string) {
  if (!text) return
  try {
    await navigator.clipboard.writeText(text)
    message.success('已复制')
  } catch {
    message.error('复制失败')
  }
}

function goRun(runId: string) {
  router.push(`/runs/${runId}`)
}

watch(
  () => [props.initialKind, props.initialTraceId] as const,
  ([k, tid]) => {
    if (tid) {
      openTrace(k === 'mcp' ? 'mcp' : 'ai', tid)
    } else if (k && (k === 'ai' || k === 'mcp') && k !== kind.value) {
      kind.value = k
      if (!traceView.active) loadLogs()
    }
  },
)

onMounted(() => {
  if (props.initialTraceId) {
    openTrace(props.initialKind === 'mcp' ? 'mcp' : 'ai', props.initialTraceId)
  }
  loadLogs()
})
</script>

<template>
  <div class="traces-panel">
    <!-- ═══ 单通道链路追踪时间轴视图 ═══ -->
    <template v-if="traceView.active">
      <div class="trace-top-bar">
        <div class="trace-top-left">
          <n-button size="small" secondary @click="backToList">
            <template #icon><ArrowLeft :size="14" /></template>
            返回日志列表
          </n-button>
          <span class="chan-badge" :class="traceView.kind">
            {{ traceView.kind === 'ai' ? 'AI' : 'MCP' }}
          </span>
          <span class="trace-title-id kf-mono">{{ traceView.traceId }}</span>
        </div>
        <div class="trace-top-right">
          <span class="trace-stat"><Clock :size="12" /> 总耗时 {{ traceView.totalDurationMs }} ms</span>
          <span class="trace-stat">步骤 {{ traceView.stepCount }}</span>
          <span
            v-for="(cnt, st) in traceView.statusCounts"
            :key="st"
            class="st-pill"
            :class="STATUS_META[st]?.cls || 'st-muted'"
          >
            {{ STATUS_META[st]?.label || st }} {{ cnt }}
          </span>
          <n-button size="small" quaternary :loading="traceView.loading" @click="openTrace(traceView.kind, traceView.traceId)">
            <template #icon><RefreshCw :size="13.5" /></template>
          </n-button>
        </div>
      </div>

      <n-spin :show="traceView.loading">
        <div v-if="!traceView.steps.length" class="trace-empty">未找到该链路 ID 的追踪记录</div>
        <div v-else class="timeline-list">
          <div v-for="(step, idx) in traceView.steps" :key="step.id" class="timeline-row">
            <div class="timeline-axis">
              <span class="axis-dot" :class="STATUS_META[step.status]?.cls || 'st-muted'"></span>
              <span v-if="idx < traceView.steps.length - 1" class="axis-line"></span>
            </div>
            <div class="timeline-card">
              <div class="timeline-card-hd" @click="traceExpanded[step.id] = !traceExpanded[step.id]">
                <ChevronDown v-if="traceExpanded[step.id]" :size="14" class="kf-muted" />
                <ChevronRight v-else :size="14" class="kf-muted" />
                <span class="step-seq kf-mono">#{{ step.seq || idx + 1 }}</span>
                <b class="step-action kf-mono">{{ step.action }}</b>
                <span v-if="step.target" class="step-target">{{ step.target }}</span>
                <span v-if="step.model" class="step-model kf-mono">{{ step.model }}</span>
                <span class="step-spacer"></span>
                <span class="st-pill" :class="STATUS_META[step.status]?.cls || 'st-muted'">
                  {{ STATUS_META[step.status]?.label || step.status }}
                </span>
                <span class="step-dur kf-mono">{{ step.duration_ms }} ms</span>
                <span class="step-time kf-muted">{{ toLocal(step.created_at) }}</span>
              </div>
              <div v-if="step.summary" class="timeline-summary">{{ step.summary }}</div>
              <div v-if="traceExpanded[step.id]" class="detail-drawer">
                <div class="detail-meta-row">
                  <span v-if="step.client">来源：<b>{{ step.client }}</b></span>
                  <span v-if="step.actor">调用者：<b>{{ step.actor }}</b></span>
                  <span v-if="step.transport">传输：<code class="kf-mono">{{ step.transport }}</code></span>
                  <span v-if="step.input_tokens || step.output_tokens">
                    Tokens：{{ step.input_tokens }} in / {{ step.output_tokens }} out
                  </span>
                  <button v-if="step.ref_run_id" type="button" class="run-jump-btn" @click="goRun(step.ref_run_id)">
                    查看运行记录 →
                  </button>
                </div>
                <div v-if="step.request_detail || step.response_detail" class="detail-boxes">
                  <div v-if="step.request_detail" class="codebox-wrap">
                    <div class="codebox-hd">
                      <span>请求详情</span>
                      <button type="button" class="mini-copy-btn" @click="copyText(step.request_detail)">
                        <Copy :size="11" /> 复制
                      </button>
                    </div>
                    <pre class="trace-codebox kf-mono">{{ step.request_detail }}</pre>
                  </div>
                  <div v-if="step.response_detail" class="codebox-wrap">
                    <div class="codebox-hd">
                      <span>响应详情</span>
                      <button type="button" class="mini-copy-btn" @click="copyText(step.response_detail)">
                        <Copy :size="11" /> 复制
                      </button>
                    </div>
                    <pre class="trace-codebox kf-mono">{{ step.response_detail }}</pre>
                  </div>
                </div>
              </div>
            </div>
          </div>
        </div>
      </n-spin>
    </template>

    <!-- ═══ 双通道日志列表视图 ═══ -->
    <template v-else>
      <div class="traces-hd">
        <div class="chan-tabs">
          <button
            type="button"
            class="chan-tab"
            :class="{ active: kind === 'ai', ai: kind === 'ai' }"
            @click="switchChannel('ai')"
          >
            AI 调用日志
            <span class="chan-cnt">{{ aiCount }}</span>
          </button>
          <button
            type="button"
            class="chan-tab"
            :class="{ active: kind === 'mcp', mcp: kind === 'mcp' }"
            @click="switchChannel('mcp')"
          >
            MCP 调用日志
            <span class="chan-cnt">{{ mcpCount }}</span>
          </button>
        </div>

        <div class="traces-hd-right">
          <button
            type="button"
            class="policy-chip"
            :disabled="!isAdmin"
            :title="isAdmin ? '点击修改日志保留策略' : '仅管理员可修改'"
            @click="isAdmin && (showPolicyEdit = !showPolicyEdit)"
          >
            <Settings2 :size="12.5" />
            <span>保留 {{ policy.retention_days }} 天 / 上限 {{ policy.max_entries }} 条</span>
          </button>
          <n-button v-if="isAdmin" size="tiny" quaternary type="error" @click="clearCurrentChannel">
            <template #icon><Trash2 :size="12.5" /></template>
            清空当前通道
          </n-button>
        </div>
      </div>

      <div v-if="showPolicyEdit && isAdmin" class="policy-edit-bar">
        <span>保留天数：</span>
        <n-input-number v-model:value="policyDraft.retention_days" :min="1" :max="365" size="tiny" style="width:92px" />
        <span>单通道条数上限：</span>
        <n-input-number v-model:value="policyDraft.max_entries" :min="100" :max="50000" :step="500" size="tiny" style="width:118px" />
        <n-button size="tiny" type="primary" :loading="savingPolicy" @click="savePolicy">保存并清理</n-button>
        <n-button size="tiny" quaternary @click="showPolicyEdit = false">取消</n-button>
      </div>

      <div class="filter-bar">
        <n-input
          v-model:value="filterQ"
          size="small"
          clearable
          placeholder="搜索链路 ID、动作/工具、目标、模型或摘要…"
          style="flex:1;min-width:220px"
          @input="onSearchInput"
          @clear="() => { page = 1; loadLogs() }"
        >
          <template #prefix><Search :size="13.5" class="kf-muted" /></template>
        </n-input>
        <n-select
          v-model:value="filterTarget"
          size="small"
          clearable
          :options="targetOptions"
          placeholder="全部目标"
          style="width:170px"
          @update:value="() => { page = 1; loadLogs() }"
        />
        <n-select
          v-model:value="filterStatus"
          size="small"
          clearable
          :options="statusOptions"
          placeholder="全部状态"
          style="width:128px"
          @update:value="() => { page = 1; loadLogs() }"
        />
        <n-button size="small" :loading="loading" @click="loadLogs">
          <template #icon><RefreshCw :size="13.5" /></template>
          刷新
        </n-button>
      </div>

      <n-spin :show="loading">
        <div class="trace-table-wrap">
          <table class="trace-table">
            <thead>
              <tr>
                <th style="width:28px"></th>
                <th style="width:114px">链路 ID</th>
                <th style="width:144px">时间</th>
                <th style="width:108px">来源</th>
                <th style="width:120px">目标</th>
                <th style="width:236px">动作 / 工具</th>
                <th>摘要</th>
                <th style="width:76px">状态</th>
                <th style="width:82px;text-align:right">耗时</th>
              </tr>
            </thead>
            <tbody>
              <tr v-if="!items.length">
                <td colspan="9" class="trace-empty-td">暂无匹配的{{ kind === 'ai' ? ' AI ' : ' MCP ' }}调用记录</td>
              </tr>
              <template v-for="row in items" :key="row.id">
                <tr class="trace-row" :class="{ expanded: expandedIds[row.id] }" @click="expandedIds[row.id] = !expandedIds[row.id]">
                  <td>
                    <ChevronDown v-if="expandedIds[row.id]" :size="13" class="kf-muted" />
                    <ChevronRight v-else :size="13" class="kf-muted" />
                  </td>
                  <td @click.stop>
                    <button
                      type="button"
                      class="trace-id-pill kf-mono"
                      :class="row.kind"
                      @click="openTrace(row.kind, row.trace_id)"
                    >
                      {{ row.trace_id }}
                    </button>
                  </td>
                  <td class="kf-muted nowrap">{{ toLocal(row.created_at) }}</td>
                  <td class="ellipsis-cell" :title="row.client">{{ row.client || '—' }}</td>
                  <td class="ellipsis-cell" :title="row.target">{{ row.target || '—' }}</td>
                  <td class="kf-mono ellipsis-cell" :title="row.action">{{ row.action }}</td>
                  <td class="summary-cell" :title="row.summary">{{ row.summary || '—' }}</td>
                  <td>
                    <span class="st-pill" :class="STATUS_META[row.status]?.cls || 'st-muted'">
                      {{ STATUS_META[row.status]?.label || row.status }}
                    </span>
                  </td>
                  <td class="kf-mono nowrap" style="text-align:right">{{ row.duration_ms }} ms</td>
                </tr>
                <tr v-if="expandedIds[row.id]" class="detail-tr">
                  <td colspan="9">
                    <div class="detail-drawer">
                      <div class="detail-meta-row">
                        <span v-if="row.model">模型：<code class="kf-mono">{{ row.model }}</code></span>
                        <span v-if="row.transport">传输：<code class="kf-mono">{{ row.transport }}</code></span>
                        <span v-if="row.actor">调用者：<b>{{ row.actor }}</b></span>
                        <span v-if="row.input_tokens || row.output_tokens">
                          Tokens：{{ row.input_tokens }} in / {{ row.output_tokens }} out
                        </span>
                        <button v-if="row.ref_run_id" type="button" class="run-jump-btn" @click="goRun(row.ref_run_id)">
                          查看运行记录 →
                        </button>
                        <span style="flex:1"></span>
                        <n-button size="tiny" type="primary" @click="openTrace(row.kind, row.trace_id)">
                          追踪完整链路
                          <template #icon><ArrowRight :size="12" /></template>
                        </n-button>
                      </div>
                      <div v-if="row.request_detail || row.response_detail" class="detail-boxes">
                        <div v-if="row.request_detail" class="codebox-wrap">
                          <div class="codebox-hd">
                            <span>请求详情</span>
                            <button type="button" class="mini-copy-btn" @click="copyText(row.request_detail)">
                              <Copy :size="11" /> 复制
                            </button>
                          </div>
                          <pre class="trace-codebox kf-mono">{{ row.request_detail }}</pre>
                        </div>
                        <div v-if="row.response_detail" class="codebox-wrap">
                          <div class="codebox-hd">
                            <span>响应详情</span>
                            <button type="button" class="mini-copy-btn" @click="copyText(row.response_detail)">
                              <Copy :size="11" /> 复制
                            </button>
                          </div>
                          <pre class="trace-codebox kf-mono">{{ row.response_detail }}</pre>
                        </div>
                      </div>
                    </div>
                  </td>
                </tr>
              </template>
            </tbody>
          </table>
        </div>
      </n-spin>

      <div v-if="total > pageSize" class="pagination-bar">
        <n-pagination
          v-model:page="page"
          :page-size="pageSize"
          :item-count="total"
          size="small"
          @update:page="loadLogs"
        />
      </div>
    </template>
  </div>
</template>

<style scoped>
.traces-panel { display: flex; flex-direction: column; gap: 11px; }
.traces-hd { display: flex; align-items: center; justify-content: space-between; gap: 10px; flex-wrap: wrap; }
.chan-tabs { display: inline-flex; gap: 6px; }
.chan-tab { border: 1px solid var(--kf-border); background: var(--kf-surface-soft); color: var(--kf-ink-2); border-radius: 7px; padding: 5px 11px; font-size: 12.5px; font-weight: 500; cursor: pointer; display: inline-flex; align-items: center; gap: 6px; transition: all 0.14s; }
.chan-tab.active.ai { border-color: var(--kf-ai-badge-ink); background: var(--kf-ai-badge-bg); color: var(--kf-ai-badge-ink); font-weight: 600; }
.chan-tab.active.mcp { border-color: var(--kf-mcp-badge-ink); background: var(--kf-mcp-badge-bg); color: var(--kf-mcp-badge-ink); font-weight: 600; }
.chan-cnt { font-size: 11px; opacity: 0.85; padding: 0 5px; border-radius: 99px; background: var(--kf-surface); }

.traces-hd-right { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.policy-chip { display: inline-flex; align-items: center; gap: 5px; border: 1px solid var(--kf-border); background: var(--kf-surface-soft); color: var(--kf-muted); border-radius: 6px; padding: 4px 9px; font-size: 11.5px; cursor: pointer; }
.policy-chip:hover:not(:disabled) { border-color: var(--kf-border-strong); color: var(--kf-ink); }
.policy-chip:disabled { cursor: default; }

.policy-edit-bar { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; padding: 8px 12px; border-radius: 7px; background: var(--kf-surface-soft); border: 1px solid var(--kf-border); font-size: 12px; color: var(--kf-ink-2); }
.filter-bar { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }

.trace-table-wrap { border: 1px solid var(--kf-border); border-radius: var(--kf-radius-sm); overflow-x: auto; background: var(--kf-surface); }
.trace-table { width: 100%; border-collapse: collapse; font-size: 12px; table-layout: fixed; min-width: 900px; }
.trace-table th { text-align: left; font-weight: 600; color: var(--kf-muted); padding: 8px 9px; border-bottom: 1px solid var(--kf-border); background: var(--kf-surface-soft); }
.trace-table td { padding: 8px 9px; border-bottom: 1px solid var(--kf-border); color: var(--kf-ink); vertical-align: middle; }
.trace-row { cursor: pointer; transition: background 0.12s; }
.trace-row:hover { background: var(--kf-surface-soft); }
.trace-row.expanded { background: var(--kf-primary-soft); }
.detail-tr td { padding: 0; background: var(--kf-surface-soft); }
.trace-empty-td { text-align: center; padding: 36px 12px; color: var(--kf-muted); }

.nowrap { white-space: nowrap; }
.ellipsis-cell { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.summary-cell { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--kf-ink-2); }

.trace-id-pill { border: 1px solid var(--kf-border); border-radius: 99px; padding: 1px 7px; font-size: 11px; cursor: pointer; }
.trace-id-pill.ai { background: var(--kf-ai-badge-bg); color: var(--kf-ai-badge-ink); }
.trace-id-pill.mcp { background: var(--kf-mcp-badge-bg); color: var(--kf-mcp-badge-ink); }
.trace-id-pill:hover { border-color: var(--kf-primary-border); }

.st-pill { display: inline-flex; align-items: center; padding: 1px 7px; border-radius: 99px; font-size: 11px; font-weight: 600; white-space: nowrap; }
.st-ok { background: var(--kf-success-bg); border: 1px solid var(--kf-success-border); color: var(--kf-success-ink); }
.st-err { background: var(--kf-danger-bg); border: 1px solid var(--kf-danger-border); color: var(--kf-danger-ink); }
.st-deny { background: var(--kf-purple-bg); border: 1px solid var(--kf-purple-border); color: var(--kf-purple-ink); }
.st-warn { background: var(--kf-warn-bg); border: 1px solid var(--kf-warn-border); color: var(--kf-warn-ink); }
.st-muted { background: var(--kf-surface-soft); border: 1px solid var(--kf-border); color: var(--kf-muted); }

.detail-drawer { padding: 10px 14px 12px; display: flex; flex-direction: column; gap: 10px; border-top: 1px solid var(--kf-border); border-bottom: 1px solid var(--kf-border-strong); }
.detail-meta-row { display: flex; align-items: center; gap: 12px; flex-wrap: wrap; font-size: 11.5px; color: var(--kf-ink-2); }
.detail-meta-row code { background: var(--kf-surface); border: 1px solid var(--kf-border); padding: 0 5px; border-radius: 4px; }
.run-jump-btn { border: none; background: transparent; color: var(--kf-primary); font-size: 11.5px; font-weight: 600; cursor: pointer; padding: 0; }
.run-jump-btn:hover { text-decoration: underline; }

.detail-boxes { display: grid; grid-template-columns: repeat(auto-fit, minmax(300px, 1fr)); gap: 10px; }
.codebox-wrap { display: flex; flex-direction: column; border: 1px solid var(--kf-code-border); border-radius: 7px; overflow: hidden; background: var(--kf-code-bg); }
.codebox-hd { display: flex; align-items: center; justify-content: space-between; padding: 4px 10px; border-bottom: 1px solid var(--kf-code-border); font-size: 11px; color: var(--kf-muted); }
.mini-copy-btn { border: none; background: transparent; color: var(--kf-ink-2); font-size: 11px; display: inline-flex; align-items: center; gap: 3px; cursor: pointer; }
.trace-codebox { margin: 0; padding: 9px 11px; color: var(--kf-code-ink); font-size: 11.5px; line-height: 1.5; max-height: 240px; overflow: auto; white-space: pre-wrap; word-break: break-word; }

.pagination-bar { display: flex; justify-content: flex-end; padding-top: 4px; }

/* 时间轴视图 */
.trace-top-bar { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; padding: 10px 12px; border: 1px solid var(--kf-border); border-radius: var(--kf-radius-sm); background: var(--kf-surface-soft); }
.trace-top-left, .trace-top-right { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.chan-badge { font-size: 11px; font-weight: 700; padding: 2px 8px; border-radius: 6px; }
.chan-badge.ai { background: var(--kf-ai-badge-bg); color: var(--kf-ai-badge-ink); }
.chan-badge.mcp { background: var(--kf-mcp-badge-bg); color: var(--kf-mcp-badge-ink); }
.trace-title-id { font-size: 14px; font-weight: 700; color: var(--kf-ink); }
.trace-stat { display: inline-flex; align-items: center; gap: 4px; font-size: 12px; color: var(--kf-ink-2); }
.trace-empty { text-align: center; padding: 48px 16px; color: var(--kf-muted); font-size: 13px; }

.timeline-list { display: flex; flex-direction: column; }
.timeline-row { display: flex; gap: 12px; }
.timeline-axis { width: 16px; display: flex; flex-direction: column; align-items: center; flex-shrink: 0; padding-top: 14px; }
.axis-dot { width: 10px; height: 10px; border-radius: 50%; flex-shrink: 0; border: 2px solid var(--kf-surface); box-shadow: 0 0 0 1px var(--kf-border-strong); }
.axis-dot.st-ok { background: var(--kf-success-ink); }
.axis-dot.st-err { background: var(--kf-danger-ink); }
.axis-dot.st-deny { background: var(--kf-purple-ink); }
.axis-dot.st-warn { background: var(--kf-warn-ink); }
.axis-dot.st-muted { background: var(--kf-muted); }
.axis-line { width: 2px; flex: 1; background: var(--kf-border); margin-top: 4px; }

.timeline-card { flex: 1; min-width: 0; border: 1px solid var(--kf-border); border-radius: 8px; background: var(--kf-surface); margin-bottom: 10px; overflow: hidden; }
.timeline-card-hd { display: flex; align-items: center; gap: 8px; padding: 10px 12px; cursor: pointer; flex-wrap: wrap; }
.timeline-card-hd:hover { background: var(--kf-surface-soft); }
.step-seq { font-size: 11px; color: var(--kf-muted); }
.step-action { font-size: 12.5px; color: var(--kf-ink); }
.step-target { font-size: 11.5px; color: var(--kf-ink-2); }
.step-model { font-size: 11px; color: var(--kf-muted); background: var(--kf-surface-soft); padding: 1px 6px; border-radius: 4px; border: 1px solid var(--kf-border); }
.step-spacer { flex: 1; }
.step-dur { font-size: 11.5px; color: var(--kf-ink-2); }
.step-time { font-size: 11px; }
.timeline-summary { padding: 0 12px 10px 36px; font-size: 12px; color: var(--kf-ink-2); }
</style>
