<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useMessage } from 'naive-ui'
import type { MenuOption } from 'naive-ui'
import { api, errMsg } from './api'
import { session, setSessionFromUser, clearSession } from './store'

const route = useRoute()
const router = useRouter()
const message = useMessage()
const activeKey = computed(() => route.path)
const isLogin = computed(() => route.path === '/login')
const isFullscreen = computed(() => !!route.meta.fullscreen)

const showPw = ref(false)
const oldPw = ref('')
const newPw = ref('')

async function loadMe() {
  if (!localStorage.getItem('kf_token') || isLogin.value) return
  try { setSessionFromUser(await api.get('/auth/me')) } catch { /* interceptor handles 401 */ }
}
onMounted(loadMe)
watch(isLogin, (v) => { if (!v) loadMe() })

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

const menuOptions: MenuOption[] = [
  { type: 'group', label: '交付流水线', key: 'g1', children: [
    { label: '概览', key: '/dashboard' }, { label: '任务区', key: '/pipelines' }, { label: '调度中心', key: '/scheduler' },
    { label: '构建记录', key: '/builds' }, { label: 'AI 测试报告', key: '/tests' }, { label: '部署与回滚', key: '/deployments' }
  ] },
  { type: 'group', label: '基础设施', key: 'g2', children: [
    { label: '目标机与环境', key: '/targets' }, { label: '服务器管理', key: '/servers' }, { label: '环境插件', key: '/toolchains' }, { label: '团队与权限', key: '/team' }, { label: '审计与告警', key: '/audit' }
  ] }
]
</script>

<template>
  <div class="kf-root">
    <router-view v-if="isLogin" />
    <n-layout v-else has-sider style="height:100vh">
      <template v-if="!isFullscreen">
      <n-layout-sider :width="224" :native-scrollbar="false" style="background:#0f172a;height:100vh" content-style="background:#0f172a;display:flex;flex-direction:column;height:100%">
        <div class="kf-brand"><span class="kf-brand-name">鲲流</span><span class="kf-brand-en">KunAIFlow</span></div>
        <n-menu class="kf-dark-menu" :value="activeKey" :options="menuOptions" :on-update:value="(k: string) => router.push(k)" />
        <div class="kf-sider-foot">KunAIProxy · KunTerminal MCP</div>
      </n-layout-sider>
      <n-layout>
        <n-layout-header class="kf-header">
          <div class="kf-flex">
            <span style="font-weight:600;font-size:15px">{{ route.name }}</span>
            <n-tag size="small" :bordered="false" type="info">实时数据</n-tag>
          </div>
          <div class="kf-flex">
            <span class="kf-muted">团队</span>
            <n-select :value="session.tenantId" :options="tenantOptions" size="small" style="width:150px" @update:value="onSwitchTenant" />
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
        <n-layout-content content-style="background:#f6f8fb"><router-view /></n-layout-content>
      </n-layout>
    </template>
      <router-view v-else />
    </n-layout>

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
.kf-brand-name { font-size:19px; font-weight:700; color:#fff; letter-spacing:1px; }
.kf-brand-en { font-size:11px; color:#64748b; letter-spacing:.4px; }
.kf-sider-foot { margin-top:auto; padding:14px 20px; font-size:11px; color:#64748b; border-top:1px solid #1e293b; }
.kf-header { position:sticky; top:0; z-index:20; flex-shrink:0; height:58px; background:#fff; border-bottom:1px solid var(--kf-border); display:flex; align-items:center; justify-content:space-between; padding:0 26px; }
.kf-dark-menu :deep(.n-menu-item-content),
.kf-dark-menu :deep(.n-menu-item-content-header) { color: #94a3b8; }
.kf-dark-menu :deep(.n-menu-item-content:hover) { background: #1e293b; }
.kf-dark-menu :deep(.n-menu-item-content:hover),
.kf-dark-menu :deep(.n-menu-item-content:hover .n-menu-item-content-header),
.kf-dark-menu :deep(.n-menu-item-content--selected),
.kf-dark-menu :deep(.n-menu-item-content--selected .n-menu-item-content-header) { color: #fff !important; }
.kf-dark-menu :deep(.n-menu-item-content--selected) { background: #2563eb; }
.kf-dark-menu :deep(.n-menu-group-header-text) { color: #64748b; font-size: 11px; }
</style>
