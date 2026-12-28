<script setup lang="ts">
import { ref, watch } from 'vue'
import { useMessage } from 'naive-ui'
import { api, errMsg } from '@/api'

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

async function initModal() {
  runBranch.value = props.defaultBranch || 'main'
  runBranchOpts.value = [{ label: runBranch.value, value: runBranch.value }]
  runParams.value = props.prefillParams
    ? Object.entries(props.prefillParams).map(([k, v]) => ({ key: k, value: String(v) }))
    : []
  if (!props.projectId) return
  loadingBranches.value = true
  try {
    const r = await api.get(`/projects/${props.projectId}/branches`)
    const list: string[] = r.branches || []
    if (list.length) {
      runBranchOpts.value = list.map(b => ({ label: b, value: b }))
    }
  } catch {
    /* fallback to manual input */
  } finally {
    loadingBranches.value = false
  }
}

watch(() => props.show, (v) => {
  if (v) initModal()
})

function addExampleParam() {
  if (runParams.value.some(p => p.key.trim().toUpperCase() === 'ENV')) {
    message.info('已有 ENV 参数')
    return
  }
  runParams.value.push({ key: 'ENV', value: 'test' })
}

async function doRun() {
  const params: Record<string, string> = {}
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
  <n-modal :show="show" style="width:580px" @update:show="(v: boolean) => emit('update:show', v)">
    <n-card :title="title || `手动触发构建 · ${pipelineName || ''}`" :bordered="false" size="small">
      <n-form label-width="90" size="small">
        <n-form-item label="构建分支">
          <n-select
            v-model:value="runBranch"
            :options="runBranchOpts"
            :loading="loadingBranches"
            filterable
            tag
            placeholder="main"
          />
        </n-form-item>
        <n-form-item label="构建参数">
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
            <div v-if="!runParams.length" class="kf-muted" style="font-size:11px">可选：传递运行时变量，供步骤中的 if 表达式或脚本使用</div>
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
