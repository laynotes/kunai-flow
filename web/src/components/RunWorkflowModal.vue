<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useMessage } from 'naive-ui'
import { api, errMsg } from '@/api'
import { branchOptionsFrom } from '@/branch'

type InputSpec = {
  key: string
  label?: string
  type?: string
  widget?: string
  options?: string[]
  default?: string
  required?: boolean
  placeholder?: string
  help?: string
}

const props = defineProps<{
  show: boolean
  pipelineId?: string
  projectId?: string
  pipelineName?: string
  defaultBranch?: string
  prefillParams?: Record<string, string>
  beforeRun?: () => Promise<string | null>
  title?: string
  submitText?: string
}>()

const emit = defineEmits<{
  (e: 'update:show', value: boolean): void
  (e: 'triggered', payload: { run_id?: string; build_id?: string; branch: string }): void
}>()

const message = useMessage()
const runBranch = ref('main')
const runBranchOpts = ref<{ label: string; value: string }[]>([])
const loadingBranches = ref(false)
const runParams = ref<{ key: string; value: string }[]>([])
const running = ref(false)

// 画布/仓库 YAML 声明的触发参数（on.workflow_dispatch.inputs）及其当前取值
const schemaInputs = ref<InputSpec[]>([])
const schemaEnv = ref<Record<string, string>>({})
const inputValues = ref<Record<string, string>>({})
const loadingSchema = ref(false)
const envExprHint = '${env.KEY}'

const envEntries = computed(() => Object.entries(schemaEnv.value || {}))
function envDisplay(v: string) {
  return String(v).startsWith('cred:') ? '（凭据）' : v
}

function applyPrefill() {
  const vals: Record<string, string> = {}
  for (const inp of schemaInputs.value) {
    const pf = props.prefillParams && inp.key in props.prefillParams ? String(props.prefillParams[inp.key]) : undefined
    let v = pf !== undefined ? pf : (inp.default ?? '')
    if (inp.type === 'boolean') {
      v = String(v).toLowerCase() === 'true' ? 'true' : 'false'
    }
    vals[inp.key] = v
  }
  inputValues.value = vals
  // 未在 schema 中声明的预填参数 → 附加参数
  const extra: { key: string; value: string }[] = []
  if (props.prefillParams) {
    for (const [k, v] of Object.entries(props.prefillParams)) {
      if (!schemaInputs.value.some(i => i.key === k)) extra.push({ key: k, value: String(v) })
    }
  }
  runParams.value = extra
}

async function loadSchema() {
  if (!props.pipelineId) {
    schemaInputs.value = []
    schemaEnv.value = {}
    applyPrefill()
    return
  }
  loadingSchema.value = true
  try {
    const r = await api.get(`/pipelines/${props.pipelineId}/inputs`, { branch: runBranch.value })
    schemaInputs.value = Array.isArray(r.inputs) ? r.inputs : []
    schemaEnv.value = r.env || {}
  } catch {
    schemaInputs.value = []
    schemaEnv.value = {}
  } finally {
    loadingSchema.value = false
    applyPrefill()
  }
}

async function loadBranches() {
  if (!props.projectId) return
  loadingBranches.value = true
  try {
    const r = await api.get(`/projects/${props.projectId}/branches`)
    const opts = branchOptionsFrom(r)
    if (opts.length) {
      runBranchOpts.value = opts
    }
  } catch {
    /* fallback to manual input */
  } finally {
    loadingBranches.value = false
  }
}

async function initModal() {
  runBranch.value = props.defaultBranch || 'main'
  runBranchOpts.value = [{ label: runBranch.value, value: runBranch.value }]
  schemaInputs.value = []
  schemaEnv.value = {}
  inputValues.value = {}
  runParams.value = []
  await Promise.all([loadSchema(), loadBranches()])
}

function onBranchPick(v: string) {
  if (v === runBranch.value) return
  runBranch.value = v
  loadSchema()
}

watch(() => props.show, (v) => {
  if (v) initModal()
})

function addExampleParam() {
  if (schemaInputs.value.some(i => i.key === 'ENV') || runParams.value.some(p => p.key.trim().toUpperCase() === 'ENV')) {
    message.info('已有 ENV 参数')
    return
  }
  runParams.value.push({ key: 'ENV', value: 'test' })
}

function inputLabel(inp: InputSpec) { return inp.label || inp.key }

async function doRun() {
  const params: Record<string, string> = {}
  // 1) 按声明渲染的表单
  for (const inp of schemaInputs.value) {
    const label = inputLabel(inp)
    if (inp.type === 'boolean') {
      params[inp.key] = inputValues.value[inp.key] === 'true' ? 'true' : 'false'
      continue
    }
    const v = String(inputValues.value[inp.key] ?? '').trim()
    if (!v) {
      if (inp.required) {
        message.warning(`请填写「${label}」`)
        return
      }
      continue
    }
    if (inp.type === 'number' && (v === '' || Number.isNaN(Number(v)))) {
      message.warning(`「${label}」必须是数字`)
      return
    }
    params[inp.key] = v
  }
  // 2) 附加参数（未声明的自定义键值）
  for (const p of runParams.value) {
    const k = p.key.trim()
    if (!k) continue
    if (k in params) {
      message.warning(`参数名「${k}」重复`)
      return
    }
    params[k] = p.value
  }
  running.value = true
  try {
    let targetId = props.pipelineId || null
    if (props.beforeRun) {
      targetId = await props.beforeRun()
      if (!targetId) return
    }
    if (!targetId) {
      message.warning('未指定工作流')
      return
    }
    const branch = runBranch.value.trim() || props.defaultBranch || 'main'
    const r = await api.post(`/pipelines/${targetId}/run`, { branch, params })
    emit('update:show', false)
    message.success(`已在分支 ${branch} 触发构建`)
    emit('triggered', { run_id: r.run_id, build_id: r.build_id, branch })
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    running.value = false
  }
}
</script>

<template>
  <n-modal :show="show" style="width:600px" @update:show="(v: boolean) => emit('update:show', v)">
    <n-card :title="title || `手动触发构建 · ${pipelineName || ''}`" :bordered="false" size="small">
      <n-form label-width="90" size="small">
        <n-form-item label="构建分支">
          <n-select
            :value="runBranch"
            :options="runBranchOpts"
            :loading="loadingBranches"
            filterable
            tag
            placeholder="main"
            @update:value="onBranchPick"
          />
        </n-form-item>

        <n-form-item v-if="envEntries.length" label="全局变量">
          <div class="run-env-preview">
            <span class="kf-muted" style="font-size:11px">来自工作流全局配置（只读）；步骤中可用 {{ envExprHint }} 引用</span>
            <div class="run-env-chips">
              <span v-for="[k, v] in envEntries" :key="k" class="run-env-chip"><span class="kf-mono">{{ k }}</span> = {{ envDisplay(v) }}</span>
            </div>
          </div>
        </n-form-item>

        <n-form-item v-if="schemaInputs.length || loadingSchema" label="触发参数">
          <div v-if="loadingSchema" class="kf-muted" style="font-size:12px">正在加载触发参数…</div>
          <div v-else class="run-inputs">
            <div v-for="inp in schemaInputs" :key="inp.key" class="run-input-row">
              <div class="run-input-label">
                <span>{{ inputLabel(inp) }}</span>
                <span v-if="inp.required" class="run-req">*</span>
                <span class="kf-mono run-input-key">{{ inp.key }}</span>
              </div>
              <template v-if="inp.type === 'boolean'">
                <n-switch
                  :value="inputValues[inp.key] === 'true'"
                  size="small"
                  @update:value="(v: boolean) => (inputValues[inp.key] = v ? 'true' : 'false')"
                />
                <span class="kf-mono run-bool-val">{{ inputValues[inp.key] === 'true' ? 'true' : 'false' }}</span>
              </template>
              <template v-else-if="inp.type === 'choice' && inp.widget === 'radio'">
                <n-radio-group v-model:value="inputValues[inp.key]" size="small">
                  <n-radio-button v-for="opt in (inp.options || [])" :key="opt" :value="opt">{{ opt }}</n-radio-button>
                  <n-radio-button v-if="!inp.required" value="">不设置</n-radio-button>
                </n-radio-group>
              </template>
              <template v-else-if="inp.type === 'choice'">
                <n-select
                  v-model:value="inputValues[inp.key]"
                  :options="(inp.options || []).map((o: string) => ({ label: o, value: o }))"
                  clearable
                  :placeholder="inp.placeholder || '请选择'"
                />
              </template>
              <template v-else-if="inp.type === 'textarea'">
                <n-input
                  v-model:value="inputValues[inp.key]"
                  type="textarea"
                  :autosize="{ minRows: 2, maxRows: 6 }"
                  :placeholder="inp.placeholder || ''"
                />
              </template>
              <template v-else>
                <n-input
                  v-model:value="inputValues[inp.key]"
                  :placeholder="inp.placeholder || (inp.type === 'number' ? '请输入数字' : '')"
                />
              </template>
              <div v-if="inp.help" class="run-input-help">{{ inp.help }}</div>
            </div>
          </div>
        </n-form-item>

        <n-form-item label="附加参数">
          <div style="width:100%">
            <div class="kf-flex" style="margin-bottom:8px">
              <n-button size="tiny" dashed @click="runParams.push({ key: '', value: '' })">+ 参数</n-button>
              <n-button size="tiny" text type="primary" @click="addExampleParam">示例 ENV=test（配合 if 条件分支）</n-button>
            </div>
            <div v-for="(p, i) in runParams" :key="i" class="kf-flex" style="margin-bottom:6px">
              <n-input v-model:value="p.key" placeholder="参数名" size="small" style="width:200px" />
              <n-input v-model:value="p.value" placeholder="值" size="small" style="flex:1" />
              <n-button size="small" quaternary @click="runParams.splice(i, 1)">×</n-button>
            </div>
            <div v-if="!runParams.length" class="kf-muted" style="font-size:11px">
              可选：未在上方声明的自定义变量，供步骤中的 if 表达式或脚本使用
            </div>
          </div>
        </n-form-item>
      </n-form>
      <template #footer>
        <div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="emit('update:show', false)">取消</n-button>
          <n-button size="small" type="primary" :loading="running" @click="doRun">{{ submitText || '开始构建' }}</n-button>
        </div>
      </template>
    </n-card>
  </n-modal>
</template>

<style scoped>
.run-env-preview { width: 100%; }
.run-env-chips { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 4px; }
.run-env-chip { font-size: 11px; background: var(--kf-surface-soft); border: 1px solid var(--kf-border); border-radius: 4px; padding: 1px 6px; color: var(--kf-ink-2); }
.run-inputs { width: 100%; }
.run-input-row { margin-bottom: 10px; }
.run-input-label { font-size: 12px; color: var(--kf-ink-2); margin-bottom: 4px; display: flex; align-items: center; gap: 4px; }
.run-input-key { font-size: 10px; color: var(--kf-muted); }
.run-req { color: var(--kf-danger-ink); }
.run-input-help { font-size: 11px; color: var(--kf-muted); margin-top: 3px; }
.run-bool-val { font-size: 11px; color: var(--kf-muted); margin-left: 6px; }
</style>
