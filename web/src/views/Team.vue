<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { useMessage } from 'naive-ui'
import KfTable from '@/components/KfTable.vue'
import { api, errMsg } from '@/api'
import { session } from '@/store'
import { toLocal } from '@/time'

const message = useMessage()
const members = ref<any[]>([])
const tenants = ref<any[]>([])
const showAdd = ref(false)
const showTenant = ref(false)
const newMember = ref({ username: '', password: '', role: 'member' })
const newTenantName = ref('')
const roleOptions = [{ label: '管理员 (admin)', value: 'admin' }, { label: '成员 (member)', value: 'member' }, { label: '只读 (viewer)', value: 'viewer' }]

const memberCols = [
  { title: '用户名', key: 'username', width: 200 },
  { title: '角色', key: 'role', width: 200 },
  { title: '加入时间', key: 'joined_at', width: 200 },
  { title: '操作', key: 'op', width: 100 }
]
const permissions = [
  { id: 'p1', action: '查看构建与报告', admin: true, member: true, viewer: true },
  { id: 'p2', action: '手动触发构建 / 一键回滚 / 执行测试', admin: true, member: true, viewer: false },
  { id: 'p3', action: '编辑流水线 / 工具链版本 / 环境', admin: true, member: true, viewer: false },
  { id: 'p4', action: '部署审批 / 管理成员 / 凭据 / 删除项目', admin: true, member: false, viewer: false },
  { id: 'p5', action: '查看与导出审计日志', admin: true, member: false, viewer: false }
]
const permCols = [
  { title: '操作', key: 'action' },
  { title: 'admin', key: 'admin', width: 120 },
  { title: 'member', key: 'member', width: 120 },
  { title: 'viewer', key: 'viewer', width: 120 }
]

async function load() {
  try {
    const [m, t] = await Promise.all([api.get('/members'), api.get('/tenants')])
    members.value = m; tenants.value = t
  } catch (e) { message.error(errMsg(e)) }
}
async function changeRole(row: any, role: string) {
  try {
    await api.put(`/members/${row.id}`, { role })
    message.success('角色已更新（对方会话已刷新权限）')
    load()
  } catch (e) { message.error(errMsg(e)); load() }
}
async function addMember() {
  try {
    await api.post('/members', newMember.value)
    showAdd.value = false
    newMember.value = { username: '', password: '', role: 'member' }
    message.success('成员已加入')
    load()
  } catch (e) { message.error(errMsg(e)) }
}
async function removeMember(row: any) {
  try { await api.del(`/members/${row.id}`); message.success('已移出团队'); load() } catch (e) { message.error(errMsg(e)) }
}
async function createTenant() {
  if (!newTenantName.value.trim()) return message.warning('请输入团队名称')
  try {
    await api.post('/tenants', { name: newTenantName.value.trim() })
    showTenant.value = false; newTenantName.value = ''
    message.success('团队已创建，可在右上角切换')
    load()
  } catch (e) { message.error(errMsg(e)) }
}
onMounted(load)
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div><h1 class="kf-title">团队与权限</h1><div class="kf-sub">多租户隔离 · 三档角色 RBAC · 审计可追溯（tenant_id + actor）</div></div>
      <div class="kf-flex">
        <n-button size="small" @click="showTenant = true">新建团队</n-button>
        <n-button v-if="session.role === 'admin'" size="small" type="primary" @click="showAdd = true">邀请成员</n-button>
      </div>
    </div>

    <n-alert type="info" :show-icon="true" style="margin-bottom:16px"
      title="新建团队可在右上角「团队」下拉框切换；切换后所有项目、流水线、构建、凭据、审计日志按 tenant_id 强制隔离。" />

    <n-card size="small" title="我所在的团队" style="margin-bottom:14px">
      <div class="kf-flex">
        <n-tag v-for="t in tenants" :key="t.id" size="small" :bordered="false" :type="t.id === session.tenantId ? 'primary' : 'default'">{{ t.name }} ({{ t.role }})</n-tag>
      </div>
    </n-card>

    <n-card size="small" title="当前团队成员" style="margin-bottom:14px">
      <KfTable :columns="memberCols" :data="members.map((m: any) => ({ ...m, joined_at: toLocal(m.joined_at), isSelf: m.username === session.username }))">
        <template #cell-username="{ row }">
          {{ row.username }}<n-tag v-if="row.isSelf" size="tiny" type="info" :bordered="false" style="margin-left:6px">你</n-tag>
        </template>
        <template #cell-role="{ row }">
          <n-select :value="row.role" :options="roleOptions" size="small" style="width:170px"
            :disabled="session.role !== 'admin' || row.isSelf"
            :title="row.isSelf ? '不能修改自己的角色' : ''" @update:value="(v: string) => changeRole(row, v)" />
        </template>
        <template #cell-op="{ row }">
          <n-button v-if="session.role === 'admin' && !row.isSelf" size="tiny" text type="error" @click="removeMember(row)">移除</n-button>
          <span v-else class="kf-muted">—</span>
        </template>
      </KfTable>
    </n-card>

    <n-card size="small" title="权限矩阵">
      <KfTable :columns="permCols" :data="permissions">
        <template #cell-admin="{ row }"><n-tag size="small" :bordered="false" :type="row.admin ? 'success' : 'default'">{{ row.admin ? '允许' : '禁止' }}</n-tag></template>
        <template #cell-member="{ row }"><n-tag size="small" :bordered="false" :type="row.member ? 'success' : 'default'">{{ row.member ? '允许' : '禁止' }}</n-tag></template>
        <template #cell-viewer="{ row }"><n-tag size="small" :bordered="false" :type="row.viewer ? 'success' : 'default'">{{ row.viewer ? '允许' : '禁止' }}</n-tag></template>
      </KfTable>
    </n-card>

    <n-modal v-model:show="showAdd" style="width:440px">
      <n-card title="添加团队成员" :bordered="false" size="small">
        <div class="kf-muted" style="margin-bottom:10px">新用户名将创建本地账号；已有用户名则直接加入当前团队</div>
        <n-form label-width="90" size="small">
          <n-form-item label="用户名"><n-input v-model:value="newMember.username" /></n-form-item>
          <n-form-item label="初始密码"><n-input v-model:value="newMember.password" type="password" show-password-on="click" placeholder="新用户必填，至少 8 位" /></n-form-item>
          <n-form-item label="角色"><n-select v-model:value="newMember.role" :options="roleOptions" /></n-form-item>
        </n-form>
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showAdd = false">取消</n-button><n-button size="small" type="primary" @click="addMember">添加</n-button>
        </div></template>
      </n-card>
    </n-modal>

    <n-modal v-model:show="showTenant" style="width:380px">
      <n-card title="新建团队（多租户）" :bordered="false" size="small">
        <n-input v-model:value="newTenantName" placeholder="团队名称，如 电商交付组" />
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showTenant = false">取消</n-button><n-button size="small" type="primary" @click="createTenant">创建</n-button>
        </div></template>
      </n-card>
    </n-modal>
  </div>
</template>
