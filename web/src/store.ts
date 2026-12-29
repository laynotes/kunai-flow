import { reactive } from 'vue'

export type UiStyle = 'linear' | 'gitlab' | 'yunxiao'

export interface UiStyleOption {
  key: UiStyle
  label: string
  desc: string
  primary: string
  sider: string
  accent: string
}

export const UI_STYLE_OPTIONS: UiStyleOption[] = [
  {
    key: 'linear',
    label: '极简科技',
    desc: 'Linear / Vercel · 克制轻盈',
    primary: '#5e6ad2',
    sider: '#f6f7f9',
    accent: '#7c86ff'
  },
  {
    key: 'gitlab',
    label: '工程紧凑',
    desc: 'GitLab / GitHub · 高密清晰',
    primary: '#2563eb',
    sider: '#f3f4f6',
    accent: '#3b82f6'
  },
  {
    key: 'yunxiao',
    label: '云效蓝',
    desc: '深海蓝侧栏 · 企业研发风',
    primary: '#1677ff',
    sider: '#0f172a',
    accent: '#38bdf8'
  }
]

function readStoredStyle(): UiStyle {
  const raw = localStorage.getItem('kf_style')
  if (raw === 'linear' || raw === 'gitlab' || raw === 'yunxiao') return raw
  return 'linear'
}

export const session = reactive({
  userId: '',
  username: localStorage.getItem('kf_username') || '',
  tenantId: localStorage.getItem('kf_tenant') || 'default',
  role: '',
  tenants: [] as { id: string; name: string }[]
})

export const uiPrefs = reactive({
  style: readStoredStyle(),
  theme: (localStorage.getItem('kf_theme') === 'dark' ? 'dark' : 'light') as 'light' | 'dark',
  density: (localStorage.getItem('kf_density') === 'compact' ? 'compact' : 'comfortable') as 'comfortable' | 'compact'
})

export function applyUiPrefs() {
  const el = document.documentElement
  el.dataset.style = uiPrefs.style
  el.classList.toggle('kf-dark', uiPrefs.theme === 'dark')
  el.classList.toggle('kf-compact', uiPrefs.density === 'compact')
}

export function setStyle(style: UiStyle) {
  uiPrefs.style = style
  localStorage.setItem('kf_style', style)
  applyUiPrefs()
}

export function toggleTheme() {
  uiPrefs.theme = uiPrefs.theme === 'dark' ? 'light' : 'dark'
  localStorage.setItem('kf_theme', uiPrefs.theme)
  applyUiPrefs()
}

export function toggleDensity() {
  uiPrefs.density = uiPrefs.density === 'compact' ? 'comfortable' : 'compact'
  localStorage.setItem('kf_density', uiPrefs.density)
  applyUiPrefs()
}

export function setSessionFromUser(u: any) {
  session.userId = u.id || u.user_id || ''
  session.username = u.username || ''
  session.tenantId = u.tenant_id || 'default'
  session.role = u.role || ''
  localStorage.setItem('kf_username', session.username)
  localStorage.setItem('kf_tenant', session.tenantId)
  if (u.tenants) session.tenants = u.tenants
}

export function clearSession() {
  localStorage.removeItem('kf_token')
  session.userId = ''
  session.role = ''
}
