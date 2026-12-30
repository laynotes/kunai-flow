<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { useMessage } from 'naive-ui'
import { Sun, Moon, SlidersHorizontal, AlertCircle, Play, Palette, ArrowRight } from 'lucide-vue-next'
import { api } from '@/api'
import { uiPrefs, toggleTheme, toggleDensity, setStyle, UI_STYLE_OPTIONS, type UiStyle } from '@/store'

const props = defineProps<{
  show: boolean
  pendingCount: number
}>()

const emit = defineEmits<{
  (e: 'update:show', v: boolean): void
  (e: 'trigger-pipeline', pipeline: any): void
}>()

const router = useRouter()
const message = useMessage()
const keyword = ref('')
const loading = ref(false)
const pipelines = ref<any[]>([])
const runs = ref<any[]>([])

const statusMap: Record<string, { label: string; type: 'success' | 'error' | 'warning' | 'info' }> = {
  succeeded: { label: '成功', type: 'success' },
  failed: { label: '失败', type: 'error' },
  running: { label: '运行中', type: 'info' },
  queued: { label: '排队中', type: 'info' },
  waiting_approval: { label: '待审批', type: 'warning' },
  awaiting_approval: { label: '待审批', type: 'warning' },
  canceled: { label: '已取消', type: 'warning' }
}

const navItems = [
  { key: '/dashboard', label: '概览', sub: 'Dashboard' },
  { key: '/pipelines', label: '任务区（工作流中心）', sub: 'Pipelines' },
  { key: '/approvals', label: '审批中心（工作流 / 部署审批）', sub: 'Approvals' },
  { key: '/builds', label: '构建记录', sub: 'Builds' },
  { key: '/deployments', label: '部署与回滚矩阵', sub: 'Deployments' },
  { key: '/monitors', label: '持续监控（拨测 / 探针指标）', sub: 'Monitors' },
  { key: '/tests', label: 'AI 测试报告', sub: 'Tests' },
  { key: '/scheduler', label: '调度中心（Cron）', sub: 'Scheduler' },
  { key: '/servers', label: '服务器管理', sub: 'Servers' },
  { key: '/toolchains', label: '环境插件', sub: 'Toolchains' },
  { key: '/ai-settings', label: 'AI 与 MCP 中心（模型 / MCP / 调用追踪）', sub: 'AI & MCP Center' },
  { key: '/ai-settings?tab=mcp', label: 'Streamable HTTP MCP 服务', sub: 'MCP Server' },
  { key: '/ai-settings?tab=traces', label: 'AI / MCP 调用链路追踪', sub: 'Call Traces' }
]

async function fetchData() {
  if (!localStorage.getItem('kf_token')) return
  loading.value = true
  try {
    const [p, r] = await Promise.all([
      api.get('/pipelines').catch(() => []),
      api.get('/runs').catch(() => [])
    ])
    pipelines.value = Array.isArray(p) ? p : []
    runs.value = Array.isArray(r) ? r.slice(0, 12) : []
  } finally {
    loading.value = false
  }
}

watch(() => props.show, (v) => {
  if (v) {
    keyword.value = ''
    fetchData()
  }
})

const q = computed(() => keyword.value.trim().toLowerCase())
const filteredPipelines = computed(() =>
  pipelines.value.filter(p => !q.value || String(p.name || '').toLowerCase().includes(q.value)).slice(0, 8)
)
const filteredRuns = computed(() =>
  runs.value.filter(r => !q.value || String(r.id || '').toLowerCase().includes(q.value) || String(r.pipeline_name || '').toLowerCase().includes(q.value)).slice(0, 6)
)
const filteredNavs = computed(() =>
  navItems.filter(n => !q.value || n.label.toLowerCase().includes(q.value) || n.sub.toLowerCase().includes(q.value))
)

function close() { emit('update:show', false) }
function go(path: string) { close(); router.push(path) }
function onToggleTheme() {
  toggleTheme()
  message.info(`已切换至${uiPrefs.theme === 'dark' ? '暗色' : '亮色'}模式`)
  close()
}
function onToggleDensity() {
  toggleDensity()
  message.info(`已切换至${uiPrefs.density === 'compact' ? '紧凑' : '舒适'}信息密度`)
  close()
}
function onPickStyle(key: UiStyle) {
  setStyle(key)
  const hit = UI_STYLE_OPTIONS.find(o => o.key === key)
  if (hit) message.success(`已切换为「${hit.label}」风格`)
  close()
}
function onTrigger(p: any) {
  close()
  emit('trigger-pipeline', p)
}

function onKeydown(e: KeyboardEvent) {
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
    e.preventDefault()
    emit('update:show', !props.show)
  }
}
onMounted(() => window.addEventListener('keydown', onKeydown))
onUnmounted(() => window.removeEventListener('keydown', onKeydown))
</script>

<template>
  <n-modal :show="show" @update:show="(v: boolean) => emit('update:show', v)" style="width: 610px; max-width: 94vw">
    <n-card :bordered="false" size="small" content-style="padding: 12px 14px">
      <div class="cmd-head">
        <span class="kf-mono cmd-kbd">⌘K</span>
        <n-input
          v-model:value="keyword"
          autofocus
          clearable
          size="small"
          placeholder="搜索工作流（可直接触发运行）、运行记录、页面或切换风格/主题…"
        />
      </div>

      <div class="cmd-body">
        <div class="cmd-sec-title">快捷操作</div>
        <div class="cmd-list">
          <div class="cmd-row" @click="onToggleTheme">
            <span class="cmd-row-main">
              <Sun v-if="uiPrefs.theme === 'dark'" :size="14" />
              <Moon v-else :size="14" />
              <span>{{ uiPrefs.theme === 'dark' ? '切换为亮色模式' : '切换为暗色模式' }}</span>
            </span>
            <n-tag size="tiny" :bordered="false">外观</n-tag>
          </div>
          <div class="cmd-row" @click="onToggleDensity">
            <span class="cmd-row-main">
              <SlidersHorizontal :size="14" />
              <span>{{ uiPrefs.density === 'compact' ? '切换为舒适信息密度' : '切换为紧凑信息密度' }}</span>
            </span>
            <n-tag size="tiny" :bordered="false">密度</n-tag>
          </div>
          <div class="cmd-row cmd-style-row">
            <span class="cmd-row-main">
              <Palette :size="14" />
              <span>切换界面风格</span>
            </span>
            <div class="cmd-style-chips">
              <button
                v-for="opt in UI_STYLE_OPTIONS"
                :key="opt.key"
                type="button"
                class="cmd-style-chip"
                :class="{ active: uiPrefs.style === opt.key }"
                @click="onPickStyle(opt.key)"
              >
                <span class="cmd-swatch" :style="{ background: opt.primary }" />
                {{ opt.label }}
              </button>
            </div>
          </div>
          <div v-if="pendingCount" class="cmd-row" @click="go('/approvals')">
            <span class="cmd-row-main">
              <AlertCircle :size="14" style="color:var(--kf-warn-ink)" />
              <span>前往审批中心（{{ pendingCount }} 个待处理）</span>
            </span>
            <n-tag size="tiny" type="warning" :bordered="false">审批</n-tag>
          </div>
        </div>

        <div class="cmd-sec-title">工作流</div>
        <div v-if="loading && !pipelines.length" class="kf-muted" style="padding: 6px 8px">加载中…</div>
        <div v-else-if="filteredPipelines.length" class="cmd-list">
          <div v-for="p in filteredPipelines" :key="p.id" class="cmd-row">
            <span class="cmd-name" @click="go(`/pipelines?id=${p.id}`)">{{ p.name }}</span>
            <div class="kf-flex" style="gap: 6px">
              <n-button size="tiny" type="primary" @click.stop="onTrigger(p)">
                <template #icon><Play :size="11" /></template>
                触发运行
              </n-button>
              <n-button size="tiny" secondary @click.stop="go(`/flow-editor?id=${p.id}`)">画布编排</n-button>
            </div>
          </div>
        </div>
        <div v-else class="kf-muted" style="padding: 6px 8px">无匹配工作流</div>

        <template v-if="filteredRuns.length">
          <div class="cmd-sec-title">最近运行</div>
          <div class="cmd-list">
            <div v-for="r in filteredRuns" :key="r.id" class="cmd-row" @click="go(`/runs/${r.id}`)">
              <span class="cmd-row-main">
                <b class="kf-mono" style="color:var(--kf-primary)">#{{ String(r.id).slice(0, 8) }}</b>
                <span>{{ r.pipeline_name || '运行记录' }}</span>
              </span>
              <n-tag size="tiny" :bordered="false" :type="statusMap[r.status]?.type || 'info'">
                {{ statusMap[r.status]?.label || r.status }}
              </n-tag>
            </div>
          </div>
        </template>

        <template v-if="filteredNavs.length">
          <div class="cmd-sec-title">页面导航</div>
          <div class="cmd-nav-grid">
            <div v-for="n in filteredNavs" :key="n.key" class="cmd-row" @click="go(n.key)">
              <span class="cmd-row-main">
                <ArrowRight :size="12" style="opacity:0.45" />
                <span>{{ n.label }}</span>
              </span>
              <span class="kf-muted kf-mono" style="font-size:10.5px">{{ n.sub }}</span>
            </div>
          </div>
        </template>
      </div>
    </n-card>
  </n-modal>
</template>

<style scoped>
.cmd-head { display: flex; align-items: center; gap: 8px; padding-bottom: 10px; border-bottom: 1px solid var(--kf-border); }
.cmd-kbd {
  padding: 3px 7px;
  border-radius: 5px;
  border: 1px solid var(--kf-border);
  background: var(--kf-surface-soft);
  color: var(--kf-muted);
  font-size: 11px;
  white-space: nowrap;
  flex-shrink: 0;
}
.cmd-body { max-height: 430px; overflow-y: auto; padding-top: 6px; }
.cmd-sec-title { font-size: 11px; font-weight: 600; color: var(--kf-muted); padding: 9px 6px 4px; }
.cmd-list { display: flex; flex-direction: column; gap: 2px; }
.cmd-nav-grid { display: grid; grid-template-columns: repeat(2, 1fr); gap: 4px; }
.cmd-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 7px 10px;
  border-radius: var(--kf-radius-sm);
  font-size: 12.5px;
  cursor: pointer;
  color: var(--kf-ink);
  transition: background-color 0.12s ease;
}
.cmd-row:hover { background: var(--kf-primary-soft); }
.cmd-style-row { cursor: default; }
.cmd-style-row:hover { background: transparent; }
.cmd-row-main { display: inline-flex; align-items: center; gap: 8px; min-width: 0; }
.cmd-name { flex: 1; font-weight: 500; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.cmd-style-chips { display: flex; align-items: center; gap: 6px; }
.cmd-style-chip {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 3px 8px;
  border-radius: 999px;
  border: 1px solid var(--kf-border);
  background: var(--kf-surface-soft);
  color: var(--kf-ink-2);
  font-size: 11.5px;
  cursor: pointer;
  transition: border-color 0.12s ease, background-color 0.12s ease;
}
.cmd-style-chip:hover { border-color: var(--kf-primary-border); }
.cmd-style-chip.active {
  background: var(--kf-primary-soft);
  border-color: var(--kf-primary-border);
  color: var(--kf-primary);
  font-weight: 600;
}
.cmd-swatch { width: 7px; height: 7px; border-radius: 50%; flex-shrink: 0; }
</style>
