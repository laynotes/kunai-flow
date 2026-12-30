<script setup lang="ts">
import { computed, h, onMounted, onUnmounted, ref, watch, type Component } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useMessage } from 'naive-ui'
import type { DropdownOption, MenuOption } from 'naive-ui'
import {
  LayoutDashboard,
  FolderKanban,
  ClipboardCheck,
  Hammer,
  Rocket,
  Activity,
  FlaskConical,
  Clock,
  Server,
  Blocks,
  Sparkles,
  Users,
  ShieldCheck,
  PanelLeftClose,
  PanelLeftOpen,
  Search,
  Sun,
  Moon,
  Palette,
  AlertCircle,
  KeyRound,
  LogOut,
  SlidersHorizontal,
  ChevronDown,
  Check,
  UserRound
} from 'lucide-vue-next'
import { api, errMsg } from './api'
import {
  session,
  setSessionFromUser,
  clearSession,
  uiPrefs,
  toggleTheme,
  toggleDensity,
  setStyle,
  UI_STYLE_OPTIONS,
  type UiStyle
} from './store'
import CommandPalette from './components/common/CommandPalette.vue'
import RunWorkflowModal from './components/flow/RunWorkflowModal.vue'
import BrandLogo from './components/common/BrandLogo.vue'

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
  window.addEventListener('kf:approvals-changed', loadPendingApprovals)
})
onUnmounted(() => {
  if (approvalTimer) clearInterval(approvalTimer)
  window.removeEventListener('kf:approvals-changed', loadPendingApprovals)
})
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
    session.defaultPassword = false
    showPw.value = false
    oldPw.value = ''; newPw.value = ''
  } catch (e) { message.error(errMsg(e)) }
}
async function logout() {
  try { await api.post('/auth/logout') } catch { /* ignore */ }
  clearSession()
  router.push('/login')
}

const iconRender = (comp: Component) => () => h(comp, { size: 16, strokeWidth: 1.8 })

const groupedMenuOptions = computed<MenuOption[]>(() => [
  { type: 'group', label: '工作台', key: 'g1', children: [
    { label: '概览', key: '/dashboard', icon: iconRender(LayoutDashboard) },
    { label: '任务区', key: '/pipelines', icon: iconRender(FolderKanban) },
    {
      label: siderCollapsed.value
        ? '审批中心'
        : () => h('div', { class: 'kf-menu-badge-row' }, [
            h('span', '审批中心'),
            pendingCount.value > 0
              ? h('span', { class: 'kf-menu-badge kf-num' }, String(pendingCount.value))
              : null
          ]),
      key: '/approvals',
      icon: iconRender(ClipboardCheck)
    },
    { label: '构建记录', key: '/builds', icon: iconRender(Hammer) }
  ] },
  { type: 'group', label: '发布与质量', key: 'g2', children: [
    { label: '部署与回滚', key: '/deployments', icon: iconRender(Rocket) },
    { label: '持续监控', key: '/monitors', icon: iconRender(Activity) },
    { label: 'AI 测试报告', key: '/tests', icon: iconRender(FlaskConical) },
    { label: '调度中心', key: '/scheduler', icon: iconRender(Clock) }
  ] },
  { type: 'group', label: '基础设施', key: 'g3', children: [
    { label: '服务器管理', key: '/servers', icon: iconRender(Server) },
    { label: '环境插件', key: '/toolchains', icon: iconRender(Blocks) },
    { label: 'AI 与 MCP 中心', key: '/ai-settings', icon: iconRender(Sparkles) },
    { label: '团队与权限', key: '/team', icon: iconRender(Users) },
    { label: '审计与告警', key: '/audit', icon: iconRender(ShieldCheck) }
  ] }
])

const GROUP_MAP: Record<string, string> = {
  '/dashboard': '工作台',
  '/pipelines': '工作台',
  '/approvals': '工作台',
  '/builds': '工作台',
  '/deployments': '发布与质量',
  '/monitors': '发布与质量',
  '/tests': '发布与质量',
  '/scheduler': '发布与质量',
  '/servers': '基础设施',
  '/toolchains': '基础设施',
  '/ai-settings': '基础设施',
  '/team': '基础设施',
  '/audit': '基础设施'
}
const currentGroup = computed(() => {
  if (route.path.startsWith('/runs/')) return '工作台'
  return GROUP_MAP[route.path] || ''
})

// 收起时把分组拍平成顶层菜单项：naive-ui 只对 level 0 的 collapsed item 显示 hover tooltip
const menuOptions = computed<MenuOption[]>(() => {
  if (!siderCollapsed.value) return groupedMenuOptions.value
  const flat: MenuOption[] = []
  groupedMenuOptions.value.forEach((g, gi) => {
    if (gi > 0) flat.push({ type: 'divider', key: 'menu-divider-' + gi })
    flat.push(...(((g as any).children || []) as MenuOption[]))
  })
  return flat
})

const currentStyleOption = computed(() => UI_STYLE_OPTIONS.find(o => o.key === uiPrefs.style) || UI_STYLE_OPTIONS[0])
const styleDropdownOptions = computed<DropdownOption[]>(() =>
  UI_STYLE_OPTIONS.map(opt => ({
    key: opt.key,
    label: () => h('div', { class: 'style-opt' }, [
      h('span', { class: 'style-swatch', style: { background: opt.sider, borderColor: 'rgba(148,163,184,0.35)' } }, [
        h('span', { class: 'style-swatch-dot', style: { background: opt.primary } })
      ]),
      h('div', { class: 'style-opt-meta' }, [
        h('div', { class: 'style-opt-title' }, opt.label),
        h('div', { class: 'style-opt-desc' }, opt.desc)
      ]),
      uiPrefs.style === opt.key ? h(Check, { size: 14, strokeWidth: 2.4, style: { color: 'var(--kf-primary)', flexShrink: 0 } }) : null
    ])
  }))
)
function onSelectStyle(k: string) {
  setStyle(k as UiStyle)
  const hit = UI_STYLE_OPTIONS.find(o => o.key === k)
  if (hit) message.success(`已切换为「${hit.label}」风格`)
}

const userMenuOptions = computed<DropdownOption[]>(() => [
  {
    key: 'role-info',
    disabled: true,
    icon: () => h(UserRound, { size: 14, strokeWidth: 1.8 }),
    label: `${session.username || 'user'} · 角色 ${session.role || '—'}`
  },
  { type: 'divider', key: 'd1' },
  {
    key: 'density',
    icon: () => h(SlidersHorizontal, { size: 14, strokeWidth: 1.8 }),
    label: `信息密度：${uiPrefs.density === 'compact' ? '紧凑（点击切舒适）' : '舒适（点击切紧凑）'}`
  },
  {
    key: 'pw',
    icon: () => h(KeyRound, { size: 14, strokeWidth: 1.8 }),
    label: '修改密码'
  },
  { type: 'divider', key: 'd2' },
  {
    key: 'out',
    icon: () => h(LogOut, { size: 14, strokeWidth: 1.8 }),
    label: '退出登录'
  }
])
function onUserMenu(k: string) {
  if (k === 'density') {
    toggleDensity()
    message.info(`已切换为${uiPrefs.density === 'compact' ? '紧凑' : '舒适'}信息密度`)
  } else if (k === 'pw') showPw.value = true
  else if (k === 'out') logout()
}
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
          class="kf-sider"
          content-style="display:flex;flex-direction:column;height:100%;background:var(--kf-sider-bg)"
        >
          <div class="kf-brand" :class="{ collapsed: siderCollapsed }" @click="router.push('/dashboard')">
            <span class="kf-brand-logo" aria-hidden="true">
              <BrandLogo :size="16" />
            </span>
            <template v-if="!siderCollapsed">
              <span class="kf-brand-name">鲲流</span>
              <span class="kf-brand-en">KunAIFlow</span>
            </template>
          </div>
          <n-menu
            class="kf-nav-menu"
            :class="{ 'kf-menu-collapsed': siderCollapsed }"
            :collapsed="siderCollapsed"
            :collapsed-width="64"
            :value="activeKey"
            :options="menuOptions"
            :on-update:value="(k: string) => router.push(k)"
          />
          <div class="kf-sider-foot" :class="{ collapsed: siderCollapsed }">
            <span v-if="!siderCollapsed">KunAIFlow · DevOps & MCP</span>
            <span v-else class="kf-mono">KF</span>
          </div>
        </n-layout-sider>
        <n-layout>
          <n-layout-header class="kf-header">
            <div class="kf-header-left">
              <button
                type="button"
                class="kf-icon-btn"
                :title="siderCollapsed ? '展开主导航' : '收起主导航'"
                :aria-label="siderCollapsed ? '展开主导航' : '折叠主导航'"
                @click="siderCollapsed = !siderCollapsed"
              >
                <PanelLeftOpen v-if="siderCollapsed" :size="16" :stroke-width="1.8" />
                <PanelLeftClose v-else :size="16" :stroke-width="1.8" />
              </button>
              <div class="kf-breadcrumb">
                <template v-if="currentGroup">
                  <span class="kf-bc-group">{{ currentGroup }}</span>
                  <span class="kf-bc-sep">/</span>
                </template>
                <span class="kf-bc-page">{{ route.name }}</span>
              </div>
              <button
                v-if="pendingCount"
                type="button"
                class="kf-approval-pill"
                title="前往审批中心处理待审批项"
                @click="router.push('/approvals')"
              >
                <AlertCircle :size="13" :stroke-width="2" />
                <span>{{ pendingCount }} 个待审批</span>
              </button>
              <button
                v-if="session.defaultPassword"
                type="button"
                class="kf-approval-pill kf-default-pw-pill"
                title="当前仍在使用初始默认密码，建议立即修改"
                @click="showPw = true"
              >
                <KeyRound :size="12" :stroke-width="2" />
                <span>默认密码未修改</span>
              </button>
            </div>

            <div class="kf-header-right">
              <button
                type="button"
                class="kf-cmd-trigger"
                title="全局命令面板 (⌘K / Ctrl+K)"
                @click="showCmd = true"
              >
                <Search :size="14" :stroke-width="1.8" />
                <span class="kf-cmd-text">搜索工作流或命令</span>
                <kbd class="kf-kbd">⌘K</kbd>
              </button>

              <n-dropdown
                trigger="click"
                placement="bottom-end"
                :options="styleDropdownOptions"
                @select="onSelectStyle"
              >
                <button type="button" class="kf-style-btn" title="切换界面风格">
                  <Palette :size="14" :stroke-width="1.8" />
                  <span>{{ currentStyleOption.label }}</span>
                  <ChevronDown :size="12" :stroke-width="2" style="opacity:0.6" />
                </button>
              </n-dropdown>

              <button
                type="button"
                class="kf-icon-btn"
                :title="uiPrefs.theme === 'dark' ? '切换亮色模式' : '切换暗色模式'"
                aria-label="切换暗色 / 亮色模式"
                @click="toggleTheme"
              >
                <Sun v-if="uiPrefs.theme === 'dark'" :size="16" :stroke-width="1.8" />
                <Moon v-else :size="16" :stroke-width="1.8" />
              </button>

              <n-select
                :value="session.tenantId"
                :options="tenantOptions"
                size="small"
                class="kf-tenant-select"
                @update:value="onSwitchTenant"
              />

              <n-dropdown trigger="click" placement="bottom-end" :options="userMenuOptions" @select="onUserMenu">
                <button type="button" class="kf-user-btn">
                  <span class="kf-avatar">{{ (session.username || 'U')[0].toUpperCase() }}</span>
                  <span class="kf-username">{{ session.username }}</span>
                  <ChevronDown :size="12" :stroke-width="2" style="opacity:0.55" />
                </button>
              </n-dropdown>
            </div>
          </n-layout-header>
          <n-layout-content content-style="background:var(--kf-bg);min-height:calc(100vh - var(--kf-header-h))">
            <router-view />
          </n-layout-content>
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
          <n-button size="small" @click="showPw = false">取消</n-button>
          <n-button size="small" type="primary" @click="changePw">保存</n-button>
        </div></template>
      </n-card>
    </n-modal>
  </div>
</template>

<style scoped>
.kf-root { height: 100vh; }

.kf-sider {
  background: var(--kf-sider-bg) !important;
  border-right: 1px solid var(--kf-sider-border);
  height: 100vh;
  transition: background-color 0.2s ease, border-color 0.2s ease;
}

.kf-brand {
  height: var(--kf-header-h);
  display: flex;
  align-items: center;
  gap: 9px;
  padding: 0 16px;
  border-bottom: 1px solid var(--kf-sider-border);
  cursor: pointer;
  flex-shrink: 0;
}
.kf-brand.collapsed { justify-content: center; padding: 0; }
.kf-brand-name {
  font-size: 16px;
  font-weight: 700;
  color: var(--kf-sider-brand-ink);
  letter-spacing: 0.4px;
}
.kf-brand-en {
  font-size: 11px;
  color: var(--kf-sider-muted);
  font-weight: 500;
}

.kf-sider-foot {
  margin-top: auto;
  padding: 12px 16px;
  font-size: 11px;
  color: var(--kf-sider-muted);
  border-top: 1px solid var(--kf-sider-border);
  text-align: center;
  white-space: nowrap;
  overflow: hidden;
}
.kf-sider-foot.collapsed { padding: 12px 0; }

.kf-header {
  position: sticky;
  top: 0;
  z-index: 20;
  flex-shrink: 0;
  height: var(--kf-header-h);
  background: var(--kf-surface);
  border-bottom: 1px solid var(--kf-border);
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 0 18px;
}
.kf-header-left, .kf-header-right {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.kf-icon-btn {
  width: 30px;
  height: 30px;
  border-radius: var(--kf-radius-sm);
  border: 1px solid transparent;
  background: transparent;
  color: var(--kf-muted);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition: background-color 0.14s ease, color 0.14s ease, border-color 0.14s ease;
  flex-shrink: 0;
}
.kf-icon-btn:hover {
  background: var(--kf-surface-soft);
  color: var(--kf-ink);
  border-color: var(--kf-border);
}

.kf-breadcrumb {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 13.5px;
  white-space: nowrap;
}
.kf-bc-group { color: var(--kf-muted); font-weight: 400; }
.kf-bc-sep { color: var(--kf-border-strong); font-size: 12px; }
.kf-bc-page { color: var(--kf-ink); font-weight: 600; }

.kf-approval-pill {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 2.5px 9px;
  border-radius: 999px;
  border: 1px solid var(--kf-warn-border);
  background: var(--kf-surface);
  color: var(--kf-warn-ink);
  font-size: 11.5px;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
  margin-left: 4px;
  transition: background-color 0.14s ease, border-color 0.14s ease;
}
.kf-approval-pill:hover {
  background: var(--kf-warn-bg);
}
.kf-default-pw-pill {
  border-color: var(--kf-danger-border);
  background: var(--kf-surface);
  color: var(--kf-danger-ink);
}
.kf-default-pw-pill:hover {
  background: var(--kf-danger-bg);
}
:deep(.kf-menu-badge-row) {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  width: 100%;
}
:deep(.kf-menu-badge) {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 18px;
  height: 17px;
  padding: 0 5px;
  border-radius: 999px;
  font-size: 10.5px;
  font-weight: 600;
  line-height: 1;
  background: var(--kf-warn-bg);
  color: var(--kf-warn-ink);
  border: 1px solid var(--kf-warn-border);
}

.kf-cmd-trigger {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  height: 30px;
  padding: 0 8px 0 10px;
  border-radius: var(--kf-radius-sm);
  border: 1px solid var(--kf-border);
  background: var(--kf-surface-soft);
  color: var(--kf-muted);
  font-size: 12.5px;
  cursor: pointer;
  transition: border-color 0.14s ease, color 0.14s ease, background-color 0.14s ease;
  white-space: nowrap;
}
.kf-cmd-trigger:hover {
  border-color: var(--kf-border-strong);
  color: var(--kf-ink);
}
.kf-cmd-text { margin-right: 12px; }
.kf-kbd {
  font-family: 'JetBrains Mono', 'SF Mono', Menlo, monospace;
  font-size: 10.5px;
  line-height: 1;
  padding: 3px 5px;
  border-radius: 4px;
  border: 1px solid var(--kf-border);
  background: var(--kf-surface);
  color: var(--kf-muted);
}

.kf-style-btn {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 30px;
  padding: 0 9px;
  border-radius: var(--kf-radius-sm);
  border: 1px solid var(--kf-border);
  background: var(--kf-surface);
  color: var(--kf-ink-2);
  font-size: 12.5px;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
  transition: border-color 0.14s ease, background-color 0.14s ease;
}
.kf-style-btn:hover {
  border-color: var(--kf-primary-border);
  background: var(--kf-surface-soft);
}

.kf-tenant-select { width: 124px; }

.kf-user-btn {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  height: 32px;
  padding: 0 8px 0 4px;
  border-radius: 999px;
  border: 1px solid transparent;
  background: transparent;
  color: var(--kf-ink);
  cursor: pointer;
  transition: background-color 0.14s ease, border-color 0.14s ease;
}
.kf-user-btn:hover {
  background: var(--kf-surface-soft);
  border-color: var(--kf-border);
}
.kf-avatar {
  width: 24px;
  height: 24px;
  border-radius: 50%;
  background: var(--kf-sider-logo-bg);
  color: var(--kf-sider-logo-ink);
  font-size: 12px;
  font-weight: 600;
  display: inline-flex;
  align-items: center;
  justify-content: center;
}
.kf-username { font-size: 12.5px; font-weight: 500; white-space: nowrap; }

/* Navigation menu purely via CSS tokens */
.kf-nav-menu { padding-top: 6px; }
.kf-nav-menu :deep(.n-menu-item-group-title) {
  color: var(--kf-sider-muted) !important;
  font-size: 11px !important;
  font-weight: 600;
  letter-spacing: 0.03em;
  height: 28px !important;
  line-height: 28px !important;
  padding-left: 18px !important;
  margin-top: 6px;
}
.kf-nav-menu :deep(.n-menu-item) {
  height: 34px !important;
  margin-top: 1px !important;
}
.kf-nav-menu :deep(.n-menu-item-content) {
  margin: 0 8px;
  padding: 0 10px !important;
  border-radius: var(--kf-radius-sm);
  height: 34px !important;
  line-height: 34px !important;
  color: var(--kf-sider-ink) !important;
  position: relative;
  transition: background-color 0.14s ease, color 0.14s ease;
}
.kf-nav-menu :deep(.n-menu-item-content::before) {
  display: none !important;
}
.kf-nav-menu :deep(.n-menu-item-content__icon),
.kf-nav-menu :deep(.n-menu-item-content-header) {
  color: var(--kf-sider-ink) !important;
  font-size: 13px;
}
.kf-nav-menu :deep(.n-menu-item-content:hover) {
  background: var(--kf-sider-hover) !important;
}
.kf-nav-menu :deep(.n-menu-item-content--selected) {
  background: var(--kf-sider-active-bg) !important;
  font-weight: 600;
}
.kf-nav-menu :deep(.n-menu-item-content--selected::after) {
  content: '';
  position: absolute;
  left: 0;
  top: 7px;
  bottom: 7px;
  width: 3px;
  border-radius: 99px;
  background: var(--kf-sider-indicator);
}
.kf-nav-menu :deep(.n-menu-item-content--selected .n-menu-item-content__icon),
.kf-nav-menu :deep(.n-menu-item-content--selected .n-menu-item-content-header) {
  color: var(--kf-sider-active-ink) !important;
}

.kf-menu-collapsed :deep(.n-menu-item-content) {
  margin: 0 10px !important;
  padding: 0 !important;
  display: flex !important;
  align-items: center;
  justify-content: center;
}
.kf-menu-collapsed :deep(.n-menu-item-content__icon) { margin-right: 0 !important; }
.kf-menu-collapsed :deep(.n-menu-item-content-header) { display: none !important; }
.kf-menu-collapsed :deep(.n-menu-divider) {
  background-color: var(--kf-sider-border);
  margin: 6px 14px;
}
</style>

<style>
.style-opt {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 3px 2px;
  min-width: 210px;
}
.style-swatch {
  width: 28px;
  height: 22px;
  border-radius: 5px;
  border: 1px solid;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
}
.style-swatch-dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
}
.style-opt-meta { flex: 1; min-width: 0; }
.style-opt-title { font-size: 12.5px; font-weight: 600; color: var(--kf-ink); line-height: 1.3; }
.style-opt-desc { font-size: 11px; color: var(--kf-muted); line-height: 1.3; }
</style>
