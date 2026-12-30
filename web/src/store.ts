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
    desc: 'Vercel / Linear · 极简黑白灰',
    primary: '#111318',
    sider: '#f7f7f8',
    accent: '#4f46e5'
  },
  {
    key: 'gitlab',
    label: '工程紧凑',
    desc: 'GitHub / GitLab · 工程高密',
    primary: '#0969da',
    sider: '#f3f4f6',
    accent: '#2f81f7'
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
  defaultPassword: false,
  tenants: [] as { id: string; name: string }[]
})

export const uiPrefs = reactive({
  style: readStoredStyle(),
  theme: (localStorage.getItem('kf_theme') === 'dark' ? 'dark' : 'light') as 'light' | 'dark',
  density: (localStorage.getItem('kf_density') === 'compact' ? 'compact' : 'comfortable') as 'comfortable' | 'compact'
})

const FAVICON_MARK = '<g transform="translate(4 4)"><path d="M3.5 14.6C6.1 8.1 11.4 4.4 20.5 4C16.8 8.1 14.9 11.3 14.1 14.2C10.7 13.1 7.1 13.5 3.5 14.6Z" fill="#ffffff"/><path d="M5.6 19.1C9.5 16.3 14.1 15.1 19.6 13.3C16.5 17.7 12.1 20.1 5.6 19.1Z" fill="#ffffff" fill-opacity="0.72"/><circle cx="19.2" cy="18.2" r="1.75" fill="#ffffff"/></g>'

function syncFavicon(style: UiStyle, theme: 'light' | 'dark') {
  let svg = ''
  if (style === 'linear') {
    svg = `<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32" viewBox="0 0 32 32"><rect x="0.75" y="0.75" width="30.5" height="30.5" rx="7.5" fill="#111318" stroke="#3f3f46" stroke-width="1"/>${FAVICON_MARK}</svg>`
  } else if (style === 'gitlab') {
    svg = `<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32" viewBox="0 0 32 32"><rect x="0.75" y="0.75" width="30.5" height="30.5" rx="7.5" fill="#0969da" stroke="rgba(255,255,255,0.22)" stroke-width="1"/>${FAVICON_MARK}</svg>`
  } else {
    svg = `<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32" viewBox="0 0 32 32"><defs><linearGradient id="g" x1="0" y1="0" x2="32" y2="32" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="#1677ff"/><stop offset="1" stop-color="#38bdf8"/></linearGradient></defs><rect x="0.75" y="0.75" width="30.5" height="30.5" rx="7.5" fill="url(#g)" stroke="rgba(255,255,255,0.22)" stroke-width="1"/>${FAVICON_MARK}</svg>`
  }
  let link = document.getElementById('kf-favicon') as HTMLLinkElement | null
  if (!link) {
    link = document.createElement('link')
    link.id = 'kf-favicon'
    link.rel = 'icon'
    link.type = 'image/svg+xml'
    document.head.appendChild(link)
  }
  link.href = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`

  const themeColors: Record<UiStyle, { light: string; dark: string }> = {
    linear: { light: '#111318', dark: '#09090b' },
    gitlab: { light: '#0969da', dark: '#0d1117' },
    yunxiao: { light: '#1677ff', dark: '#0b1120' }
  }
  let meta = document.querySelector('meta[name="theme-color"]') as HTMLMetaElement | null
  if (!meta) {
    meta = document.createElement('meta')
    meta.name = 'theme-color'
    document.head.appendChild(meta)
  }
  meta.content = themeColors[style][theme]
}

export function applyUiPrefs() {
  const el = document.documentElement
  el.dataset.style = uiPrefs.style
  el.classList.toggle('kf-dark', uiPrefs.theme === 'dark')
  el.classList.toggle('kf-compact', uiPrefs.density === 'compact')
  syncFavicon(uiPrefs.style, uiPrefs.theme)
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
  if (typeof u.default_password === 'boolean') session.defaultPassword = u.default_password
  localStorage.setItem('kf_username', session.username)
  localStorage.setItem('kf_tenant', session.tenantId)
  if (u.tenants) session.tenants = u.tenants
}

export function clearSession() {
  localStorage.removeItem('kf_token')
  session.userId = ''
  session.role = ''
  session.defaultPassword = false
}
