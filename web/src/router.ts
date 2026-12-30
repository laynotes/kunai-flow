import { createRouter, createWebHashHistory } from 'vue-router'

const router = createRouter({
  history: createWebHashHistory(),
  routes: [
    { path: '/', redirect: '/dashboard' },
    { path: '/login', name: '登录', component: () => import('@/views/Login.vue'), meta: { public: true } },
    { path: '/dashboard', name: '概览', component: () => import('@/views/Dashboard.vue') },
    { path: '/flow-editor', name: '工作流编辑器', component: () => import('@/views/FlowEditor.vue'), meta: { fullscreen: true } },
    { path: '/pipelines', name: '任务区', component: () => import('@/views/Pipelines.vue') },
    { path: '/approvals', name: '审批中心', component: () => import('@/views/Approvals.vue') },
    { path: '/scheduler', name: '调度中心', component: () => import('@/views/Scheduler.vue') },
    { path: '/builds', name: '构建记录', component: () => import('@/views/Builds.vue') },
    { path: '/runs/:id', name: '运行链路', component: () => import('@/views/RunDetail.vue') },
    { path: '/tests', name: 'AI 测试报告', component: () => import('@/views/Tests.vue') },
    { path: '/deployments', name: '部署与回滚', component: () => import('@/views/Deployments.vue') },
    { path: '/monitors', name: '持续监控', component: () => import('@/views/Monitors.vue') },
    { path: '/targets', redirect: '/toolchains' },
    { path: '/servers', name: '服务器管理', component: () => import('@/views/Servers.vue') },
    { path: '/toolchains', name: '环境插件', component: () => import('@/views/Toolchains.vue') },
    { path: '/ai-settings', name: 'AI 与 MCP 中心', component: () => import('@/views/AiSettings.vue') },
    { path: '/ai-center', redirect: '/ai-settings' },
    { path: '/team', name: '团队与权限', component: () => import('@/views/Team.vue') },
    { path: '/audit', name: '审计与告警', component: () => import('@/views/Audit.vue') }
  ]
})

router.beforeEach(to => {
  if (!to.meta.public && !localStorage.getItem('kf_token')) return '/login'
  return true
})

export default router
