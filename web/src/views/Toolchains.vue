<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import { useRouter } from 'vue-router'
import { useMessage } from 'naive-ui'
import { api, errMsg } from '@/api'
import { stackPresets, type PluginSpec, type StackSpec } from '@/toolchains'

const router = useRouter()
const message = useMessage()
const activeTab = ref('java')
const loading = ref(false)
const localProbe = ref<Record<string, string>>({})

const selected = reactive<Record<string, Record<string, string>>>({})
for (const s of Object.values(stackPresets)) {
  selected[s.key] = {}
  for (const p of s.plugins) selected[s.key][p.key] = p.defaultValue
}

const stacks = computed(() => Object.values(stackPresets))

let autoSelected = false
async function loadProbe() {
  loading.value = true
  try {
    const r = await api.get('/targets')
    localProbe.value = r.local_probe || {}
    if (!autoSelected) {
      autoSelected = true
      // 首次加载把默认版本对齐本机实际已装版本（如 JDK 21），避免默认值显示"未匹配"
      for (const s of Object.values(stackPresets)) {
        for (const pl of s.plugins) {
          const got = extractVersion(localProbe.value[pl.probeKey] || '', pl.probeKey)
          if (got && pl.options.includes(got)) selected[s.key][pl.key] = got
        }
      }
    }
  } catch (e) { message.error(errMsg(e)) } finally { loading.value = false }
}

function extractVersion(raw: string, key: string): string {
  if (!raw) return ''
  if (key === 'java') {
    const m = raw.match(/"([^"]+)"/)
    if (m) return m[1].startsWith('1.') ? (m[1].split('.')[1] || '') : (m[1].split('.')[0] || '')
  }
  if (key === 'maven') {
    const m = raw.match(/Maven\s+([\d.]+)/)
    return m ? m[1].split('.').slice(0, 2).join('.') : ''
  }
  if (key === 'rust') return raw.replace(/^rustc\s+/, '').split(/\s+/)[0] || ''
  if (key === 'go') {
    const tok = raw.split(/\s+/).find(t => /^go\d/.test(t))
    return tok ? tok.slice(2) : ''
  }
  const m = raw.match(/\d+/)
  return m ? m[0] : ''
}

function matchState(p: PluginSpec, stackKey: string) {
  const want = selected[stackKey]?.[p.key] ?? ''
  const raw = localProbe.value[p.probeKey] || ''
  const got = extractVersion(raw, p.probeKey)
  if (!want) return { type: 'info' as const, label: '未启用此插件', detail: '流水线 preflight 将跳过该插件' }
  if (!got) return { type: 'warning' as const, label: '本机未检测到', detail: '本机未安装该工具；若流水线配置在异机执行，会在远端目标机上探测' }
  let ok = false
  if (p.key === 'jdk') ok = got === want
  else if (p.key === 'maven') ok = got === want || (want === '3.9' && got === '3.8')
  else if (p.key === 'rust') ok = want === 'stable' || got === want || got.startsWith(`${want}.`)
  else ok = got === want || got.startsWith(`${want}.`)
  return ok
    ? { type: 'success' as const, label: `本机匹配 · ${got}`, detail: raw }
    : { type: 'warning' as const, label: `本机未匹配 · 当前 ${got}`, detail: '本机版本与所选不一致；可在异机目标上执行或调整版本' }
}

function createWithStack(stack: StackSpec) {
  const q: Record<string, string> = { new: '1', lang: stack.key }
  for (const [k, v] of Object.entries(selected[stack.key])) if (v) q[k] = v
  router.push({ path: '/pipelines', query: q })
}

onMounted(loadProbe)
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div><h1 class="kf-title">环境插件</h1><div class="kf-sub">按语言分类管理构建环境声明 · preflight 探测版本 · 不自动下载安装</div></div>
      <div class="kf-flex">
        <n-button size="small" :loading="loading" @click="loadProbe">刷新本机探测</n-button>
        <n-button size="small" type="primary" @click="createWithStack(stackPresets[activeTab])">按当前环境新建流水线</n-button>
      </div>
    </div>

    <n-card size="small">
      <n-tabs v-model:value="activeTab" type="line" animated>
        <n-tab-pane v-for="s in stacks" :key="s.key" :name="s.key" :tab="s.label">
          <div class="kf-muted" style="margin-bottom:14px">{{ s.desc }}</div>

          <n-grid :cols="2" :x-gap="14" :y-gap="14">
            <n-gi v-for="p in s.plugins" :key="p.key">
              <n-card size="small" embedded>
                <div class="kf-flex" style="justify-content:space-between;margin-bottom:10px">
                  <b style="font-size:14px">{{ p.name }}</b>
                </div>
                <div style="margin-bottom:10px">
                  <div class="kf-muted" style="margin-bottom:6px">支持版本（可多版本按需选择）</div>
                  <div class="kf-flex" style="gap:6px;margin-bottom:10px">
                    <n-tag v-for="v in p.options" :key="v" size="small" :bordered="false"
                      :type="selected[s.key][p.key] === v ? 'primary' : 'default'" style="cursor:pointer"
                      @click="selected[s.key][p.key] = v">{{ v }}</n-tag>
                  </div>
                  <n-select :value="selected[s.key][p.key]" :options="p.options.map(o => ({ label: o, value: o }))"
                    :filterable="!!p.allowCustom" :tag="!!p.allowCustom" clearable size="small"
                    placeholder="选择或输入版本（留空则不检查）" @update:value="(v: string | null) => selected[s.key][p.key] = v || ''" />
                </div>
                <div class="kf-flex" style="margin:8px 0">
                  <n-tag size="small" :bordered="false" :type="matchState(p, s.key).type">
                    {{ matchState(p, s.key).label }}
                  </n-tag>
                  <span class="kf-muted">{{ localProbe[p.probeKey] || matchState(p, s.key).detail }}</span>
                </div>
                <div class="kf-muted">{{ p.envHint }}</div>
              </n-card>
            </n-gi>
          </n-grid>

          <n-card size="small" style="margin-top:16px;background:#f8fafc">
            <div class="kf-flex" style="justify-content:space-between">
              <div>
                <b>生成的流水线默认参数</b>
                <div class="kf-muted" style="margin-top:4px">构建命令：<code class="kf-mono">{{ s.buildCmd }}</code> · 制品路径：<code class="kf-mono">{{ s.artifacts }}</code></div>
              </div>
            </div>
          </n-card>
        </n-tab-pane>
      </n-tabs>
    </n-card>

    <n-alert type="warning" :show-icon="true" style="margin-top:14px"
      title="执行与隔离边界：本机执行直接在控制面子进程运行；异机通过 KunTerminal MCP 探测与执行；Docker 执行需控制面机器已安装 Docker。工具链版本必须由目标机提前安装（推荐 sdkman / nvm / rustup 管理），流水线不会自动下载安装。" />
  </div>
</template>
