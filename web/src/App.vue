<script setup lang="ts">
import { zhCN, dateZhCN, type GlobalThemeOverrides } from 'naive-ui'
import Shell from './Shell.vue'

const themeOverrides: GlobalThemeOverrides = {
  common: {
    primaryColor: '#2563eb', primaryColorHover: '#3b82f6', primaryColorPressed: '#1d4ed8', primaryColorSuppl: '#3b82f6',
    borderRadius: '8px', borderRadiusSmall: '6px',
    fontFamily: 'Inter, -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", sans-serif',
    bodyColor: '#f6f8fb', cardColor: '#ffffff', dividerColor: '#e6ebf2'
  },
  Card: { titleFontSize: '15px', titleFontWeight: '600', padding: '16px 20px' },
  Tag: { borderRadius: '5px' }
}
</script>

<template>
  <n-config-provider :locale="zhCN" :date-locale="dateZhCN" :theme-overrides="themeOverrides">
    <n-message-provider>
      <n-dialog-provider>
        <Shell />
      </n-dialog-provider>
    </n-message-provider>
  </n-config-provider>
</template>

<style>
.kf-root { height: 100vh; }
</style>
