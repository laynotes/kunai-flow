import { reactive } from 'vue'

export const session = reactive({
  userId: '',
  username: localStorage.getItem('kf_username') || '',
  tenantId: localStorage.getItem('kf_tenant') || 'default',
  role: '',
  tenants: [] as { id: string; name: string }[]
})

export const uiPrefs = reactive({
  theme: (localStorage.getItem('kf_theme') === 'dark' ? 'dark' : 'light') as 'light' | 'dark',
  density: (localStorage.getItem('kf_density') === 'compact' ? 'compact' : 'comfortable') as 'comfortable' | 'compact'
})

export function applyUiPrefs() {
  document.documentElement.classList.toggle('kf-dark', uiPrefs.theme === 'dark')
  document.documentElement.classList.toggle('kf-compact', uiPrefs.density === 'compact')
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
