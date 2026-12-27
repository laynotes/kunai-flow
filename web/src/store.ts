import { reactive } from 'vue'

export const session = reactive({
  userId: '',
  username: localStorage.getItem('kf_username') || '',
  tenantId: localStorage.getItem('kf_tenant') || 'default',
  role: '',
  tenants: [] as { id: string; name: string }[]
})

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
