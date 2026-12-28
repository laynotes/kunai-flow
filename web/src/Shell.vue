<script setup lang="ts">
import { computed, h, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useMessage } from 'naive-ui'
import type { MenuOption } from 'naive-ui'
import { api, errMsg } from './api'
import { session, setSessionFromUser, clearSession, uiPrefs, toggleTheme, toggleDensity } from './store'
import CommandPalette from './components/CommandPalette.vue'
import RunWorkflowModal from './components/RunWorkflowModal.vue'

const route = useRoute()
const router = useRouter()
const message = useMessage()
const activeKey = computed(() => route.path)
const isLogin = computed(() => route.path === '/login')
const isFullscreen = computed(() => !!route.meta.fullscreen)

const siderCollapsed = ref(localStorage.getItem('kf_sider_collapsed') === '1')
watch(siderCollapsed, v => localStorage.setItem('kf_sider_collapsed', v ? '1' : '0'))

const pendingApprovals = ref<any[]>([])
const pendingCount = computed(() => pendingApprovals.value.length)
let approvalTimer: number | undefined

const showCmd = ref(false)
const showQuickRun = ref(false)
const quickRunTarget = ref<any>(null)

const showPw = ref(false)
const oldPw = ref('')
const newPw = ref('')

async function loadPendingApprovals() {
  if (!localStorage.getItem('kf_token') || isLogin.value) return
  try {
    const r = await api.get('/approvals/pending')
    pendingApprovals.value = Array.isArray(r) ? r : []
  } catch { /* ignore */ }
}

async function loadMe() {
  if (!localStorage.getItem('kf_token') || isLogin.value) return
  try { setSessionFromUser(await api.get('/auth/me')) } catch { /* interceptor handles 401 */ }
  loadPendingApprovals()
}
onMounted(() => {
  loadMe()
  approvalTimer = window.setInterval(loadPendingApprovals, 15000)
})
onUnmounted(() => { if (approvalTimer) clearInterval(approvalTimer) })
watch(isLogin, (v) => { if (!v) loadMe() })

function onCmdTriggerPipeline(p: any) {
  quickRunTarget.value = p
  showQuickRun.value = true
}
function onQuickRunTriggered(payload: { run_id?: string; build_id?: string }) {
  if (payload.run_id) router.push(`/runs/${payload.run_id}`)
  else if (payload.build_id) router.push(`/builds?id=${payload.build_id}`)
}

const tenantOptions = computed(() => session.tenants.map(t => ({ label: t.name || t.id, value: t.id })))
async function onSwitchTenant(tid: string) {
  if (tid === session.tenantId) return
  try {
    const r = await api.post('/auth/switch-tenant', { tenant_id: tid })
    localStorage.setItem('kf_token', r.token)
    setSessionFromUser(r.user)
    location.reload()
  } catch (e) { message.error(errMsg(e)) }
}
async function changePw() {
  try {
    await api.post('/auth/change-password', { old_password: oldPw.value, new_password: newPw.value })
    message.success('密码已更新')
    showPw.value = false
    oldPw.value = ''; newPw.value = ''
  } catch (e) { message.error(errMsg(e)) }
}
async function logout() {
  try { await api.post('/auth/logout') } catch { /* ignore */ }
  clearSession()
  router.push('/login')
}

const ic = (s: string) => () => h('span', { style: 'font-size:16px' }, s)
const groupedMenuOptions: MenuOption[] = [
  { type: 'group', label: '工作台', key: 'g1', children: [
    { label: '概览', key: '/dashboard', icon: ic('📊') },
    { label: '任务区', key: '/pipelines', icon: ic('🗂') },
    { label: '构建记录', key: '/builds', icon: ic('🔨') }
  ] },
  { type: 'group', label: '发布与质量', key: 'g2', children: [
    { label: '部署与回滚', key: '/deployments', icon: ic('🚀') },
    { label: 'AI 测试报告', key: '/tests', icon: ic('🧪') },
    { label: '调度中心', key: '/scheduler', icon: ic('⏰') }
  ] },
  { type: 'group', label: '基础设施', key: 'g3', children: [
    { label: '服务器管理', key: '/servers', icon: ic('🖥') },
    { label: '环境插件', key: '/toolchains', icon: ic('🧩') },
    { label: '团队与权限', key: '/team', icon: ic('👥') },
    { label: '审计与告警', key: '/audit', icon: ic('🛡') }
  ] }
]
// 收起时把分组拍平成顶层菜单项：naive-ui 只对 level 0 的 collapsed item 显示 hover tooltip（显示菜单名）
const menuOptions = computed<MenuOption[]>(() => {
  if (!siderCollapsed.value) return groupedMenuOptions
  const flat: MenuOption[] = []
  groupedMenuOptions.forEach((g, gi) => {
    if (gi > 0) flat.push({ type: 'divider', key: 'menu-divider-' + gi })
    flat.push(...(((g as any).children || []) as MenuOption[]))
  })
  return flat
})
</script>

<template>
  <div class="kf-root">
    <router-view v-if="isLogin" />
    <n-layout v-else has-sider style="height:100vh">
      <template v-if="!isFullscreen">
        <n-layout-sider
          v-model:collapsed="siderCollapsed"
          collapse-mode="width"
          :collapsed-width="64"
          :width="216"
          :native-scrollbar="false"
          style="background:#0f172a;height:100vh"
          content-style="background:#0f172a;display:flex;flex-direction:column;height:100%"
        >
          <div class="kf-brand" :class="{ collapsed: siderCollapsed }">
            <span class="kf-brand-name">{{ siderCollapsed ? '鲲' : '鲲流' }}</span>
            <span v-if="!siderCollapsed" class="kf-brand-en">KunAIFlow</span>
          </div>
          <n-menu
            class="kf-dark-menu"
            :class="{ 'kf-menu-collapsed': siderCollapsed }"
            :collapsed="siderCollapsed"
            :collapsed-width="64"
            :value="activeKey"
            :options="menuOptions"
            :on-update:value="(k: string) => router.push(k)"
          />
          <div class="kf-sider-foot" :style="siderCollapsed ? 'padding:14px 0' : ''">{{ siderCollapsed ? 'KF' : 'KunAIProxy · KunAIFlow' }}</div>
        </n-layout-sider>
        <n-layout>
          <n-layout-header class="kf-header">
            <div class="kf-flex">
              <n-button size="tiny" quaternary @click="siderCollapsed = !siderCollapsed" :title="siderCollapsed ? '展开主导航' : '折叠主导航'">
                {{ siderCollapsed ? '☰ 展开' : '◧ 收起' }}
              </n-button>
              <span style="font-weight:600;font-size:15px">{{ route.name }}</span>
              <n-tag size="small" :bordered="false" type="info">实时数据</n-tag>
              <n-tag
                v-if="pendingCount"
                size="small"
                type="warning"
                style="cursor:pointer"
                @click="router.push('/builds')"
              >
                ⏸ {{ pendingCount }} 个待审批 →
              </n-tag>
            </div>
            <div class="kf-flex">
              <n-button size="small" secondary @click="showCmd = true" title="全局命令面板 (⌘K / Ctrl+K)">
                🔍 全局命令 <span class="kf-mono" style="margin-left:6px;opacity:.65;font-size:11px">⌘K</span>
              </n-button>
              <n-button size="small" quaternary @click="toggleDensity" title="切换信息密度（舒适 / 紧凑）">
                {{ uiPrefs.density === 'compact' ? '紧凑' : '舒适' }}
              </n-button>
              <n-button size="small" quaternary @click="toggleTheme" title="切换暗色 / 亮色模式">
                {{ uiPrefs.theme === 'dark' ? '☀ 亮色' : '☾ 暗色' }}
              </n-button>
              <span class="kf-muted">团队</span>
              <n-select :value="session.tenantId" :options="tenantOptions" size="small" style="width:140px" @update:value="onSwitchTenant" />
              <n-dropdown trigger="click" :options="[
                { label: '修改密码', key: 'pw' }, { label: '退出登录', key: 'out' }
              ]" @select="(k: string) => k === 'pw' ? showPw = true : logout()">
                <div class="kf-flex" style="gap:8px;cursor:pointer">
                  <n-avatar round :size="28" style="background:#2563eb">{{ (session.username || 'U')[0].toUpperCase() }}</n-avatar>
                  <span style="font-size:13px">{{ session.username }}</span>
                  <n-tag size="small" :bordered="false" type="success">{{ session.role }}</n-tag>
                </div>
              </n-dropdown>
            </div>
          </n-layout-header>
          <n-layout-content content-style="background:var(--kf-bg)"><router-view /></n-layout-content>
        </n-layout>
      </template>
      <router-view v-else />
    </n-layout>

    <CommandPalette
      v-if="!isLogin"
      v-model:show="showCmd"
      :pending-count="pendingCount"
      @trigger-pipeline="onCmdTriggerPipeline"
    />

    <RunWorkflowModal
      v-model:show="showQuickRun"
      :pipeline-id="quickRunTarget?.id"
      :project-id="quickRunTarget?.project_id"
      :pipeline-name="quickRunTarget?.name"
      @triggered="onQuickRunTriggered"
    />

    <n-modal v-model:show="showPw" style="width:420px">
      <n-card title="修改密码" :bordered="false" size="small">
        <n-form label-width="90" size="small">
          <n-form-item label="原密码"><n-input v-model:value="oldPw" type="password" show-password-on="click" /></n-form-item>
          <n-form-item label="新密码"><n-input v-model:value="newPw" type="password" show-password-on="click" placeholder="至少 8 位" /></n-form-item>
        </n-form>
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showPw = false">取消</n-button><n-button size="small" type="primary" @click="changePw">保存</n-button>
        </div></template>
      </n-card>
    </n-modal>
  </div>
</template>

<style scoped>
.kf-root { height: 100vh; }
.kf-brand { height:58px; display:flex; align-items:center; gap:10px; padding:0 20px; border-bottom:1px solid #1e293b; }
.kf-brand.collapsed { justify-content:center; padding:0; }
.kf-brand-name { font-size:19px; font-weight:700; color:#fff; letter-spacing:1px; }
.kf-brand-en { font-size:11px; color:#64748b; letter-spacing:.4px; }
.kf-sider-foot { margin-top:auto; padding:14px 20px; font-size:11px; color:#64748b; border-top:1px solid #1e293b; text-align:center; }
.kf-header { position:sticky; top:0; z-index:20; flex-shrink:0; height:58px; background:var(--kf-surface); border-bottom:1px solid var(--kf-border); display:flex; align-items:center; justify-content:space-between; padding:0 22px; }
.kf-dark-menu :deep(.n-menu-item-content),
.kf-dark-menu :deep(.n-menu-item-content-header) { color: #94a3b8; }
.kf-dark-menu :deep(.n-menu-item-content:hover) { background: #1e293b; }
.kf-dark-menu :deep(.n-menu-item-content:hover),
.kf-dark-menu :deep(.n-menu-item-content:hover .n-menu-item-content-header),
.kf-dark-menu :deep(.n-menu-item-content--selected),
.kf-dark-menu :deep(.n-menu-item-content--selected .n-menu-item-content-header) { color: #fff !important; }
.kf-dark-menu :deep(.n-menu-item-content--selected) { background: #2563eb; }
.kf-dark-menu :deep(.n-menu-item-group-title) { color: #64748b; font-size: 11px; white-space: nowrap; }
.kf-menu-collapsed :deep(.n-menu-item-content) {
  padding-left: 0 !important;
  padding-right: 0 !important;
  display: flex !important;
  align-items: center;
  justify-content: center;
}
.kf-menu-collapsed :deep(.n-menu-item-content__icon) { margin-right: 0 !important; }
.kf-menu-collapsed :deep(.n-menu-item-content-header) { display: none !important; }
.kf-menu-collapsed :deep(.n-menu-divider) { background-color: #1e293b; margin: 6px 14px; }
</style>
