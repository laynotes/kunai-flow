<script setup lang="ts">
import { computed, onMounted } from 'vue'
import { darkTheme, zhCN, dateZhCN, type GlobalThemeOverrides } from 'naive-ui'
import Shell from './Shell.vue'
import { uiPrefs, applyUiPrefs } from './store'

onMounted(applyUiPrefs)

const activeTheme = computed(() => (uiPrefs.theme === 'dark' ? darkTheme : null))

const themeOverrides = computed<GlobalThemeOverrides>(() => {
  const isDark = uiPrefs.theme === 'dark'
  const isCompact = uiPrefs.density === 'compact'
  return {
    common: {
      primaryColor: '#2563eb',
      primaryColorHover: '#3b82f6',
      primaryColorPressed: '#1d4ed8',
      primaryColorSuppl: '#3b82f6',
      borderRadius: '8px',
      borderRadiusSmall: '6px',
      fontFamily: 'Inter, -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", sans-serif',
      bodyColor: isDark ? '#0b1120' : '#f6f8fb',
      cardColor: isDark ? '#111827' : '#ffffff',
      dividerColor: isDark ? '#1f2937' : '#e6ebf2'
    },
    Card: {
      titleFontSize: isCompact ? '14px' : '15px',
      titleFontWeight: '600',
      padding: isCompact ? '10px 14px' : '16px 20px'
    },
    Tag: { borderRadius: '5px' }
  }
})
</script>

<template>
  <n-config-provider :theme="activeTheme" :locale="zhCN" :date-locale="dateZhCN" :theme-overrides="themeOverrides">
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
