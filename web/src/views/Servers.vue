<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { useDialog, useMessage } from 'naive-ui'
import { api, errMsg } from '@/api'
import { confirmDialog } from '@/confirm'
import { session } from '@/store'
import { toLocal } from '@/time'

const message = useMessage()
const dialog = useDialog()
const servers = ref<any[]>([])
const loading = ref(false)
const showModal = ref(false)
const editId = ref<string | null>(null)
const saving = ref(false)
const testing = ref<string | null>(null)
const testResult = ref<{ name: string; detail: string } | null>(null)
const showTest = ref(false)
const form = ref({ name: '', protocol: 'sftp', host: '', port: 22 as number | null, username: '', password: '', remote_dir: '' })

async function load() {
  loading.value = true
  try { servers.value = await api.get('/servers') }
  catch (e) { message.error(errMsg(e)) }
  finally { loading.value = false }
}
function openNew() {
  editId.value = null
  form.value = { name: '', protocol: 'sftp', host: '', port: 22, username: '', password: '', remote_dir: '' }
  showModal.value = true
}
function openEdit(s: any) {
  editId.value = s.id
  form.value = { name: s.name, protocol: s.protocol, host: s.host, port: s.port, username: s.username, password: '', remote_dir: s.remote_dir || '' }
  showModal.value = true
}
async function save() {
  if (!form.value.name.trim() || !form.value.host.trim() || !form.value.username.trim()) return message.warning('请填写名称、主机和用户名')
  if (!editId.value && !form.value.password.trim()) return message.warning('请填写登录密码（加密保存）')
  saving.value = true
  try {
    const body = { ...form.value, port: form.value.port || (form.value.protocol === 'ftp' ? 21 : 22) }
    if (editId.value) await api.put(`/servers/${editId.value}`, body)
    else await api.post('/servers', body)
    showModal.value = false
    message.success(editId.value ? '服务器已更新' : '服务器已添加，密码已加密保存')
    load()
  } catch (e) { message.error(errMsg(e)) } finally { saving.value = false }
}
async function del(s: any) {
  if (!await confirmDialog(dialog, { title: '删除服务器', content: `确认删除服务器「${s.name}」？引用它的上传步骤需要重新选择目标。`, positiveText: '确认删除', negativeText: '取消' })) return
  try { await api.del(`/servers/${s.id}`); message.success('已删除'); load() }
  catch (e) { message.error(errMsg(e)) }
}
async function test(s: any) {
  testing.value = s.id
  try {
    const r = await api.post(`/servers/${s.id}/test`, {})
    message.success(`「${s.name}」连接成功`)
    testResult.value = { name: s.name, detail: r.detail || '连接成功' }
    showTest.value = true
  } catch (e) { message.error(`「${s.name}」连接失败：${errMsg(e)}`) }
  finally { testing.value = null }
}
onMounted(load)
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div>
        <h1 class="kf-title">服务器管理</h1>
        <div class="kf-sub">维护 SSH / SFTP / FTP 服务器（密码 AES-256-GCM 加密不回显）· 可用于工作流「上传产物」节点与「指定服务器打包」执行位置</div>
      </div>
      <div class="kf-flex" style="gap:8px">
        <n-button size="small" :loading="loading" @click="load">刷新</n-button>
        <n-button size="small" type="primary" @click="openNew">+ 新建服务器</n-button>
      </div>
    </div>

    <n-card size="small">
      <n-table :bordered="false" :single-line="false" size="small">
        <thead><tr><th>名称</th><th>协议</th><th>主机</th><th>用户名</th><th>默认远端目录</th><th>凭据</th><th>创建时间</th><th style="text-align:right">操作</th></tr></thead>
        <tbody>
          <tr v-for="s in servers" :key="s.id">
            <td><b>{{ s.name }}</b></td>
            <td><n-tag size="tiny" :bordered="false" :type="s.protocol === 'sftp' ? 'success' : 'info'">{{ s.protocol.toUpperCase() }}</n-tag></td>
            <td class="kf-mono">{{ s.host }}:{{ s.port }}</td>
            <td>{{ s.username }}</td>
            <td class="kf-mono kf-muted">{{ s.remote_dir || '—' }}</td>
            <td><n-tag size="tiny" :bordered="false" :type="s.has_password ? 'success' : 'warning'">{{ s.has_password ? '已加密' : '未配置' }}</n-tag></td>
            <td class="kf-muted">{{ toLocal(s.created_at) }}</td>
            <td style="text-align:right"><span class="row-ops">
              <n-button size="tiny" text type="primary" :loading="testing === s.id" @click="test(s)">测试连接</n-button>
              <n-button size="tiny" text @click="openEdit(s)">编辑</n-button>
              <n-button v-if="session.role === 'admin'" size="tiny" text type="error" @click="del(s)">删除</n-button>
            </span></td>
          </tr>
          <tr v-if="!servers.length"><td colspan="8" class="kf-muted">还没有服务器，点击右上角「+ 新建服务器」添加 SSH / SFTP / FTP 服务器</td></tr>
        </tbody>
      </n-table>
      <div class="kf-muted" style="margin-top:10px">在工作流画布添加「上传产物」节点可上传文件到服务器；在全局配置「执行位置」选「指定服务器（SSH）」可在该服务器上打包执行。</div>
    </n-card>

    <n-modal v-model:show="showModal" style="width:520px">
      <n-card :title="editId ? '编辑服务器' : '新建服务器'" :bordered="false" size="small">
        <n-form label-width="110" size="small">
          <n-form-item label="名称"><n-input v-model:value="form.name" placeholder="如：测试环境 FTP" /></n-form-item>
          <n-form-item label="协议">
            <n-radio-group v-model:value="form.protocol" @update:value="(v: string) => { if (!editId) form.port = v === 'ftp' ? 21 : 22 }">
              <n-radio value="sftp">SFTP（SSH）</n-radio><n-radio value="ssh">SSH（命令执行）</n-radio><n-radio value="ftp">FTP</n-radio>
            </n-radio-group>
          </n-form-item>
          <n-form-item label="主机地址"><n-input v-model:value="form.host" placeholder="192.168.1.10 或 sftp.example.com" class="kf-mono" /></n-form-item>
          <n-form-item label="端口"><n-input-number v-model:value="form.port" :min="1" :max="65535" style="width:140px" /></n-form-item>
          <n-form-item label="用户名"><n-input v-model:value="form.username" /></n-form-item>
          <n-form-item label="登录密码">
            <n-input v-model:value="form.password" type="password" show-password-on="click" autocomplete="off"
              :placeholder="editId ? '留空保持不变' : '加密存入数据库，不回显'" />
          </n-form-item>
          <n-form-item label="默认远端目录"><n-input v-model:value="form.remote_dir" placeholder="/var/www/releases（节点可覆盖）" class="kf-mono" /></n-form-item>
        </n-form>
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showModal = false">取消</n-button>
          <n-button size="small" type="primary" :loading="saving" @click="save">保存</n-button>
        </div></template>
      </n-card>
    </n-modal>

    <n-modal v-model:show="showTest" style="width:600px">
      <n-card :title="`连接详情 · ${testResult?.name || ''}`" :bordered="false" size="small">
        <pre class="kf-log">{{ testResult?.detail }}</pre>
      </n-card>
    </n-modal>
  </div>
</template>

<style scoped>
.row-ops { display: inline-flex; gap: 10px; align-items: center; }
</style>
