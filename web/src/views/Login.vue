<script setup lang="ts">
import { ref } from 'vue'
import { useRouter } from 'vue-router'
import { useMessage } from 'naive-ui'
import { ShieldCheck } from 'lucide-vue-next'
import { api, errMsg } from '@/api'
import { setSessionFromUser } from '@/store'

const router = useRouter()
const message = useMessage()
const username = ref('admin')
const password = ref('')
const loading = ref(false)

async function submit() {
  loading.value = true
  try {
    const r = await api.post('/auth/login', { username: username.value, password: password.value })
    localStorage.setItem('kf_token', r.token)
    setSessionFromUser(r.user)
    router.push('/dashboard')
  } catch (e) {
    message.error(errMsg(e))
  } finally { loading.value = false }
}
</script>

<template>
  <div class="login-shell">
    <div class="login-grid" aria-hidden="true" />
    <div class="login-glow" aria-hidden="true" />
    <div class="login-card">
      <div class="login-brand">
        <span class="login-logo">
          <svg width="22" height="22" viewBox="0 0 24 24" fill="none">
            <path d="M4 12c2.5-4.5 6.2-6 10-4.2L20 5l-2.2 5.4c1.2 1.8 1 4.2-.8 5.8-2.8 2.5-8.5 2.4-13-4.2Z" stroke="currentColor" stroke-width="2" stroke-linejoin="round" />
            <circle cx="14.5" cy="11.5" r="1.4" fill="currentColor" />
          </svg>
        </span>
        <div>
          <h1 class="login-title">鲲流 <span class="login-en">KunAIFlow</span></h1>
          <div class="login-sub">AI 交付流水线 · 本机 / 异机打包 · 测试与回滚</div>
        </div>
      </div>

      <n-form label-placement="top" @keyup.enter="submit">
        <n-form-item label="用户名">
          <n-input v-model:value="username" size="large" placeholder="admin" />
        </n-form-item>
        <n-form-item label="密码">
          <n-input v-model:value="password" size="large" type="password" show-password-on="click" placeholder="请输入密码" />
        </n-form-item>
      </n-form>

      <n-button type="primary" size="large" block :loading="loading" @click="submit">
        登录工作台
      </n-button>

      <div class="login-tip">
        <ShieldCheck :size="14" :stroke-width="1.8" style="flex-shrink:0;color:var(--kf-primary)" />
        <span>默认账号 <code class="kf-mono">admin</code> / <code class="kf-mono">kunaiflow123</code>，登录后右上角可改密</span>
      </div>
    </div>
  </div>
</template>

<style scoped>
.login-shell {
  position: relative;
  height: 100vh;
  display: flex;
  align-items: center;
  justify-content: center;
  background: var(--kf-bg);
  overflow: hidden;
  padding: 20px;
}
.login-grid {
  position: absolute;
  inset: 0;
  background-image:
    linear-gradient(to right, var(--kf-border) 1px, transparent 1px),
    linear-gradient(to bottom, var(--kf-border) 1px, transparent 1px);
  background-size: 40px 40px;
  opacity: 0.45;
  mask-image: radial-gradient(ellipse 60% 55% at 50% 50%, #000 35%, transparent 100%);
  -webkit-mask-image: radial-gradient(ellipse 60% 55% at 50% 50%, #000 35%, transparent 100%);
  pointer-events: none;
}
.login-glow {
  position: absolute;
  width: 680px;
  height: 420px;
  border-radius: 50%;
  background: radial-gradient(circle, var(--kf-primary-soft) 0%, transparent 70%);
  filter: blur(28px);
  pointer-events: none;
}
.login-card {
  position: relative;
  width: 416px;
  max-width: 100%;
  padding: 32px 30px 26px;
  border-radius: 14px;
  background: var(--kf-surface);
  border: 1px solid var(--kf-border);
  box-shadow: 0 20px 50px rgba(15, 23, 42, 0.08);
}
html.kf-dark .login-card {
  box-shadow: 0 24px 60px rgba(0, 0, 0, 0.45);
}
.login-brand {
  display: flex;
  align-items: center;
  gap: 12px;
  margin-bottom: 24px;
}
.login-logo {
  width: 42px;
  height: 42px;
  border-radius: 11px;
  background: var(--kf-primary);
  color: #fff;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  box-shadow: 0 6px 18px var(--kf-primary-soft);
}
.login-title {
  margin: 0;
  font-size: 20px;
  font-weight: 700;
  color: var(--kf-ink);
  letter-spacing: -0.02em;
  line-height: 1.25;
}
.login-en {
  font-size: 13px;
  font-weight: 500;
  color: var(--kf-muted);
  margin-left: 4px;
}
.login-sub {
  font-size: 12px;
  color: var(--kf-muted);
  margin-top: 3px;
}
.login-tip {
  margin-top: 16px;
  padding: 9px 11px;
  border-radius: var(--kf-radius-sm);
  background: var(--kf-surface-soft);
  border: 1px solid var(--kf-border);
  color: var(--kf-muted);
  font-size: 11px;
  display: flex;
  align-items: center;
  gap: 7px;
  line-height: 1.4;
  white-space: nowrap;
}
.login-tip code {
  font-size: 11px;
  color: var(--kf-ink-2);
  background: var(--kf-surface);
  border: 1px solid var(--kf-border);
  padding: 0 4px;
  border-radius: 4px;
}
</style>
