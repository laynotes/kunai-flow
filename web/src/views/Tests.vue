<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useMessage } from 'naive-ui'
import { FlaskConical, CheckCircle2, XCircle } from 'lucide-vue-next'
import KfTable from '@/components/common/KfTable.vue'
import { api, errMsg } from '@/api'
import { toLocal } from '@/time'

const message = useMessage()
const cases = ref<any[]>([])
const runs = ref<any[]>([])
const projects = ref<any[]>([])
const checkedKeys = ref<string[]>([])

const showManual = ref(false)
const showAi = ref(false)
const showRun = ref(false)
const aiLoading = ref(false)
const runLoading = ref(false)
const runBaseUrl = ref('http://127.0.0.1:8080')
const runAll = ref(true)
const rerunCaseIds = ref<string[] | null>(null)
const aiProjectId = ref('')
const aiOpenapi = ref('')
const resultFilter = ref<'all' | 'failed'>('all')
const expandedResultId = ref<string | null>(null)

const manual = ref({ project_id: '', name: '', method: 'GET', path: '/api/health', expected_status: 200, body: '', expected_contains: '' })

const latestResults = computed(() => {
  const m: Record<string, any> = {}
  for (const r of runs.value) {
    for (const res of r.results || []) if (!m[res.case_id]) m[res.case_id] = { ...res, run_id: r.id, run_started: r.started_at, base_url: r.base_url }
  }
  return m
})
const failedCaseIds = computed(() =>
  Object.entries(latestResults.value)
    .filter(([, res]) => res.status !== 'passed')
    .map(([cid]) => cid)
)
const passRate = computed<number | null>(() => {
  const t = runs.value.reduce((a, r) => a + (r.total || 0), 0)
  const p = runs.value.reduce((a, r) => a + (r.passed || 0), 0)
  return t ? Math.round(p / t * 100) : null
})
const projectNameMap = computed(() => Object.fromEntries(projects.value.map((p: any) => [p.id, p.name])))
const caseMap = computed(() => Object.fromEntries(cases.value.map((c: any) => [c.id, c])))
const filterProject = ref<string | null>(null)
const filteredCases = computed(() => cases.value.filter((c: any) => !filterProject.value || c.project_id === filterProject.value))

const cols = [
  { title: '选择', key: 'check', width: 60 },
  { title: '所属项目', key: 'project_id', width: 130 },
  { title: '用例名', key: 'name' },
  { title: '方法 / 路径', key: 'req', width: 300 },
  { title: '预期', key: 'expected', width: 100 },
  { title: '来源', key: 'ai_generated', width: 100 },
  { title: '最近结果', key: 'last', width: 140 },
  { title: '操作', key: 'op', width: 90 }
]
async function load() {
  const [c, r, p] = await Promise.all([api.get('/test-cases'), api.get('/test-runs'), api.get('/projects')])
  cases.value = c; runs.value = r; projects.value = p
  if (!manual.value.project_id && p[0]) manual.value.project_id = p[0].id
  if (!aiProjectId.value && p[0]) aiProjectId.value = p[0].id
  if (r[0]?.base_url) runBaseUrl.value = r[0].base_url
  if (!expandedResultId.value && r[0]?.results) {
    const firstFail = r[0].results.find((x: any) => x.status !== 'passed')
    if (firstFail) expandedResultId.value = firstFail.id || firstFail.case_id
  }
}
function toggleCheck(id: string, v: boolean) {
  if (v) { if (!checkedKeys.value.includes(id)) checkedKeys.value.push(id) }
  else checkedKeys.value = checkedKeys.value.filter(x => x !== id)
}
function openRun(all: boolean, customIds?: string[]) {
  runAll.value = all
  rerunCaseIds.value = customIds || null
  showRun.value = true
}
function openRerunFailed() {
  if (!failedCaseIds.value.length) return message.info('当前没有失败用例')
  openRun(false, [...failedCaseIds.value])
}

async function createManual() {
  try {
    await api.post('/test-cases', { ...manual.value, kind: 'api', body: manual.value.body || null, headers: {} })
    showManual.value = false
    message.success('用例已保存')
    load()
  } catch (e) { message.error(errMsg(e)) }
}
async function genAi() {
  aiLoading.value = true
  try {
    const r = await api.post('/ai/generate-cases', { project_id: aiProjectId.value, openapi: aiOpenapi.value })
    message.success(`KunAIProxy 已生成并落库 ${r.count} 条确定性用例`)
    showAi.value = false
    load()
  } catch (e) { message.error(errMsg(e)) } finally { aiLoading.value = false }
}
async function runCases() {
  runLoading.value = true
  try {
    const ids = rerunCaseIds.value ? rerunCaseIds.value : (runAll.value ? [] : checkedKeys.value)
    await api.post('/test-runs', { case_ids: ids, base_url: runBaseUrl.value })
    showRun.value = false
    rerunCaseIds.value = null
    message.success('测试执行完成')
    await load()
  } catch (e) { message.error(errMsg(e)) } finally { runLoading.value = false }
}
async function delCase(c: any) {
  try { await api.del(`/test-cases/${c.id}`); load() } catch (e) { message.error(errMsg(e)) }
}
async function delChecked() {
  if (!checkedKeys.value.length) return
  try {
    for (const id of [...checkedKeys.value]) await api.del(`/test-cases/${id}`)
    checkedKeys.value = []
    message.success('已删除选中用例')
    load()
  } catch (e) { message.error(errMsg(e)) }
}
function toggleExpandResult(res: any) {
  const key = res.id || res.case_id
  expandedResultId.value = expandedResultId.value === key ? null : key
}
function visibleRunResults(r: any) {
  const list = r.results || []
  return resultFilter.value === 'failed' ? list.filter((x: any) => x.status !== 'passed') : list
}
onMounted(load)
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div><h1 class="kf-title">AI 测试报告</h1></div>
      <div class="kf-flex">
        <n-button size="small" @click="showManual = true">新增用例</n-button>
        <n-button v-if="failedCaseIds.length" size="small" type="error" @click="openRerunFailed">重跑失败 ({{ failedCaseIds.length }})</n-button>
        <n-button size="small" @click="openRun(false)" :disabled="!checkedKeys.length" :title="!checkedKeys.length ? '请先勾选要执行的用例' : ''">执行选中 ({{ checkedKeys.length }})</n-button>
        <n-button size="small" type="error" secondary :disabled="!checkedKeys.length" :title="!checkedKeys.length ? '请先勾选要删除的用例' : ''" @click="delChecked">批量删除 ({{ checkedKeys.length }})</n-button>
        <n-button size="small" @click="openRun(true)">执行全部</n-button>
        <n-button size="small" type="primary" @click="showAi = true">OpenAPI 生成用例</n-button>
      </div>
    </div>

    <div class="kf-kpi-grid">
      <div class="kf-kpi-card">
        <div class="kf-kpi-top">
          <span class="kf-kpi-label">用例总数</span>
          <span class="kf-kpi-icon purple"><FlaskConical :size="15" :stroke-width="1.9" /></span>
        </div>
        <div class="kf-kpi-val">{{ cases.length }}</div>
        <div class="kf-kpi-foot">AI 生成 {{ cases.filter(t => t.ai_generated).length }} · 人工 {{ cases.filter(t => !t.ai_generated).length }}</div>
      </div>
      <div class="kf-kpi-card">
        <div class="kf-kpi-top">
          <span class="kf-kpi-label">累计通过率</span>
          <span class="kf-kpi-icon success"><CheckCircle2 :size="15" :stroke-width="1.9" /></span>
        </div>
        <template v-if="passRate !== null">
          <div class="kf-kpi-val success">{{ passRate }}%</div>
          <n-progress type="line" :percentage="passRate" :show-indicator="false" :status="failedCaseIds.length ? 'warning' : 'success'" :height="5" />
        </template>
        <template v-else>
          <div class="kf-kpi-val muted">—</div>
          <div class="kf-kpi-foot">暂无测试批次</div>
        </template>
      </div>
      <div class="kf-kpi-card">
        <div class="kf-kpi-top">
          <span class="kf-kpi-label">最近失败用例</span>
          <span class="kf-kpi-icon" :class="failedCaseIds.length ? 'danger' : 'success'"><XCircle :size="15" :stroke-width="1.9" /></span>
        </div>
        <div class="kf-kpi-val" :class="failedCaseIds.length ? 'danger' : ''">{{ failedCaseIds.length }}</div>
        <div class="kf-kpi-foot">共 {{ runs.length }} 个批次 · 最近：{{ runs[0] ? toLocal(runs[0].started_at) : '—' }}</div>
      </div>
    </div>

    <!-- Recent Test Runs with Expandable Request / Expected / Actual Diff -->
    <n-card size="small" style="margin-bottom:16px">
      <template #header>
        <div class="kf-flex" style="justify-content:space-between;width:100%">
          <b>最近测试结果与断言对比（点击用例展开 Request / Expected / Actual）</b>
          <n-button-group size="tiny">
            <n-button :type="resultFilter === 'all' ? 'primary' : 'default'" @click="resultFilter = 'all'">全部</n-button>
            <n-button :type="resultFilter === 'failed' ? 'error' : 'default'" @click="resultFilter = 'failed'">仅失败 ({{ failedCaseIds.length }})</n-button>
          </n-button-group>
        </div>
      </template>
      <template v-if="runs.length">
        <div v-for="r in runs.slice(0, 4)" :key="r.id" style="margin-bottom:14px">
          <div class="kf-flex" style="margin-bottom:8px">
            <n-tag size="small" :bordered="false" :type="r.status === 'succeeded' ? 'success' : 'error'">{{ r.passed }}/{{ r.total }} 通过</n-tag>
            <span class="kf-muted">{{ toLocal(r.started_at) }} · {{ r.base_url || '—' }}</span>
          </div>
          <div v-for="res in visibleRunResults(r)" :key="res.id || res.case_id" class="tc-item" :class="{ failed: res.status !== 'passed' }">
            <div class="tc-head" @click="toggleExpandResult(res)">
              <div class="kf-flex" style="gap:8px">
                <span class="kf-mono" style="color:var(--kf-muted)">{{ expandedResultId === (res.id || res.case_id) ? '▾' : '▸' }}</span>
                <n-tag size="tiny" :bordered="false" :type="res.status === 'passed' ? 'success' : 'error'">{{ res.status === 'passed' ? '通过' : '失败' }}</n-tag>
                <span v-if="caseMap[res.case_id]" class="kf-mono" style="font-weight:700;color:var(--kf-primary)">{{ caseMap[res.case_id].method }} {{ caseMap[res.case_id].path }}</span>
                <b style="font-size:12px">{{ res.name }}</b>
              </div>
              <div class="kf-flex" style="gap:8px">
                <span class="kf-mono kf-muted">{{ res.duration_ms ?? 0 }}ms</span>
                <n-button v-if="res.status !== 'passed' && res.case_id" size="tiny" type="primary" secondary @click.stop="openRun(false, [res.case_id])">重跑此条</n-button>
              </div>
            </div>
            <div v-if="expandedResultId === (res.id || res.case_id)" class="tc-diff-grid">
              <div class="tc-panel">
                <div class="tc-panel-title">REQUEST</div>
                <pre class="kf-log" style="max-height:160px">{{ caseMap[res.case_id] ? `${caseMap[res.case_id].method} ${r.base_url || ''}${caseMap[res.case_id].path}\n${caseMap[res.case_id].body || '(无请求体)'}` : '(未关联用例定义)' }}</pre>
              </div>
              <div class="tc-panel">
                <div class="tc-panel-title" style="color:var(--kf-success-ink)">EXPECTED ASSERTION</div>
                <pre class="kf-log" style="max-height:160px">{{ caseMap[res.case_id] ? `HTTP Status: ${caseMap[res.case_id].expected_status}\nContains: ${caseMap[res.case_id].expected_contains || '(无字符串约束)'}` : 'HTTP 200' }}</pre>
              </div>
              <div class="tc-panel">
                <div class="tc-panel-title" :style="{ color: res.status === 'passed' ? 'var(--kf-primary)' : 'var(--kf-danger-ink)' }">ACTUAL RESPONSE</div>
                <pre class="kf-log" style="max-height:160px">{{ res.error || res.response_body || res.body || (res.status === 'passed' ? `HTTP ${res.actual_status || caseMap[res.case_id]?.expected_status || 200} OK (${res.duration_ms}ms)` : '执行失败') }}</pre>
              </div>
            </div>
          </div>
        </div>
      </template>
      <n-empty v-else description="还没有测试运行记录" size="small" class="kf-empty-compact" />
    </n-card>

    <n-card size="small">
      <template #header><div class="kf-flex" style="justify-content:space-between;width:100%">
        <b>用例库</b>
        <n-select v-model:value="filterProject" :options="projects.map((p: any) => ({ label: p.name, value: p.id }))" clearable size="small" placeholder="按项目筛选" style="width:150px" />
      </div></template>
      <KfTable :columns="cols" :data="filteredCases.map(c => ({ ...c, req: `${c.method} ${c.path}` }))" empty="还没有测试用例，点击右上角「新增用例」或「由 OpenAPI 生成用例」">
        <template #cell-project_id="{ row }">{{ projectNameMap[row.project_id] || '—' }}</template>
        <template #cell-check="{ row }"><n-checkbox :checked="checkedKeys.includes(row.id)" @update:checked="(v: boolean) => toggleCheck(row.id, v)" /></template>
        <template #cell-req="{ row }"><span class="kf-mono"><b style="color:var(--kf-primary)">{{ row.method }}</b> {{ row.path }}</span></template>
        <template #cell-ai_generated="{ row }">
          <n-tag size="small" :bordered="false" :type="row.ai_generated ? 'primary' : 'default'">{{ row.ai_generated ? 'AI 落库' : '人工' }}</n-tag>
        </template>
        <template #cell-last="{ row }">
          <template v-if="latestResults[row.id]">
            <n-tag size="small" :bordered="false" :type="latestResults[row.id].status === 'passed' ? 'success' : 'error'">
              {{ latestResults[row.id].status === 'passed' ? `通过 (${latestResults[row.id].duration_ms}ms)` : '失败' }}
            </n-tag>
          </template>
          <span v-else class="kf-muted">未执行</span>
        </template>
        <template #cell-op="{ row }"><n-button size="tiny" text type="error" @click="delCase(row)">删除</n-button></template>
      </KfTable>
    </n-card>

    <n-modal v-model:show="showManual" style="width:560px">
      <n-card title="新增确定性 API 用例" :bordered="false" size="small">
        <n-form label-width="100" size="small">
          <n-form-item label="所属项目"><n-select v-model:value="manual.project_id" :options="projects.map(p => ({ label: p.name, value: p.id }))" /></n-form-item>
          <n-form-item label="用例名"><n-input v-model:value="manual.name" placeholder="查询订单成功" /></n-form-item>
          <n-form-item label="请求"><div class="kf-flex">
            <n-select v-model:value="manual.method" :options="['GET','POST','PUT','DELETE','PATCH'].map(m => ({ label: m, value: m }))" style="width:110px" />
            <n-input v-model:value="manual.path" placeholder="/api/v1/orders" style="flex:1" /></div></n-form-item>
          <n-form-item label="期望状态码"><n-input-number v-model:value="manual.expected_status" :min="100" :max="599" size="small" /></n-form-item>
          <n-form-item label="期望包含"><n-input v-model:value="manual.expected_contains" placeholder="响应体需包含的字符串（可选）" /></n-form-item>
          <n-form-item label="请求体"><n-input v-model:value="manual.body" type="textarea" placeholder='{"item":"book"}（JSON，可选）' :rows="3" /></n-form-item>
        </n-form>
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showManual = false">取消</n-button><n-button size="small" type="primary" @click="createManual">保存</n-button>
        </div></template>
      </n-card>
    </n-modal>

    <n-modal v-model:show="showRun" style="width:440px">
      <n-card :title="rerunCaseIds ? `重跑 ${rerunCaseIds.length} 条失败用例` : runAll ? '执行全部 API 用例' : `执行选中的 ${checkedKeys.length} 条用例`" :bordered="false" size="small">
        <n-form label-width="90" size="small">
          <n-form-item label="目标地址"><n-input v-model:value="runBaseUrl" placeholder="http://127.0.0.1:8080" /></n-form-item>
        </n-form>
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showRun = false">取消</n-button><n-button size="small" type="primary" :loading="runLoading" @click="runCases">开始执行</n-button>
        </div></template>
      </n-card>
    </n-modal>

    <n-modal v-model:show="showAi" style="width:620px">
      <n-card title="KunAIProxy 生成 API 用例" :bordered="false" size="small">
        <n-form label-width="110" size="small">
          <n-form-item label="所属项目"><n-select v-model:value="aiProjectId" :options="projects.map(p => ({ label: p.name, value: p.id }))" /></n-form-item>
          <n-form-item label="OpenAPI"><n-input v-model:value="aiOpenapi" type="textarea" :rows="8"
            placeholder='粘贴 OpenAPI JSON 内容（以 { 开头），或填写本机 OpenAPI 文件绝对路径' /></n-form-item>
        </n-form>
        <div class="kf-muted">需配置后端环境变量 KUNAIPROXY_URL 与 KUNAIPROXY_API_KEY；生成后自动落库为可审、可复跑用例，不直接决定发布。</div>
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showAi = false">取消</n-button><n-button size="small" type="primary" :loading="aiLoading" @click="genAi">生成并落库</n-button>
        </div></template>
      </n-card>
    </n-modal>
  </div>
</template>

<style scoped>
.tc-item { border: 1px solid var(--kf-border); border-radius: 8px; margin-bottom: 8px; overflow: hidden; }
.tc-item.failed { border-color: rgba(239, 68, 68, 0.35); }
.tc-head { display: flex; align-items: center; justify-content: space-between; padding: 8px 12px; cursor: pointer; background: var(--kf-surface); }
.tc-head:hover { background: var(--kf-surface-soft); }
.tc-diff-grid { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 10px; padding: 10px 12px; border-top: 1px solid var(--kf-border); background: var(--kf-surface-soft); }
.tc-panel-title { font-size: 10px; font-weight: 700; color: var(--kf-muted); margin-bottom: 4px; letter-spacing: .4px; }
</style>
