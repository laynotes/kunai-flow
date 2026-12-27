import axios from 'axios'

const http = axios.create({ baseURL: '/api', timeout: 30000 })

http.interceptors.request.use(cfg => {
  const t = localStorage.getItem('kf_token')
  if (t) cfg.headers.Authorization = `Bearer ${t}`
  return cfg
})

http.interceptors.response.use(r => r, err => {
  if (err.response?.status === 401) {
    localStorage.removeItem('kf_token')
    if (!location.hash.includes('/login')) location.hash = '#/login'
  }
  return Promise.reject(err)
})

export const api = {
  get: (url: string, params?: Record<string, any>) => http.get(url, { params }).then(r => r.data),
  post: (url: string, body?: any) => http.post(url, body || {}).then(r => r.data),
  put: (url: string, body?: any) => http.put(url, body).then(r => r.data),
  del: (url: string) => http.delete(url).then(r => r.data)
}

export function errMsg(e: any): string {
  return e?.response?.data?.error || e?.message || String(e)
}

export function tokenQuery(): string {
  return encodeURIComponent(localStorage.getItem('kf_token') || '')
}
