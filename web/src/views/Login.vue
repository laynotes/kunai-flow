<script setup lang="ts">
import { ref } from 'vue'
import { useRouter } from 'vue-router'
import { useMessage } from 'naive-ui'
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
  <div style="height:100vh;display:flex;align-items:center;justify-content:center;background:#0f172a">
    <n-card style="width:400px" title="登录鲲流 KunAIFlow">
      <div class="kf-sub" style="margin-bottom:20px">AI 交付流水线 · 本机 / 异机打包 · 测试与回滚</div>
      <n-form label-placement="top" @keyup.enter="submit">
        <n-form-item label="用户名"><n-input v-model:value="username" placeholder="admin" /></n-form-item>
        <n-form-item label="密码"><n-input v-model:value="password" type="password" show-password-on="click" placeholder="初始密码见 README / 部署说明" /></n-form-item>
      </n-form>
      <n-button type="primary" block :loading="loading" @click="submit">登录</n-button>
      <div class="kf-muted" style="margin-top:12px">首次启动默认 admin / kunaiflow123，登录后请在右上角修改密码</div>
    </n-card>
  </div>
</template>
