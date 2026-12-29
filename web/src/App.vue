<script setup lang="ts">
import { computed, onMounted } from 'vue'
import { darkTheme, zhCN, dateZhCN, type GlobalThemeOverrides } from 'naive-ui'
import Shell from './Shell.vue'
import { uiPrefs, applyUiPrefs, type UiStyle } from './store'

onMounted(applyUiPrefs)

const activeTheme = computed(() => (uiPrefs.theme === 'dark' ? darkTheme : null))

const PALETTE: Record<UiStyle, {
  light: { primary: string; hover: string; pressed: string; bg: string; card: string; surfaceSoft: string; border: string; divider: string; ink: string }
  dark: { primary: string; hover: string; pressed: string; bg: string; card: string; surfaceSoft: string; border: string; divider: string; ink: string }
  radius: string
  radiusSm: string
}> = {
  linear: {
    light: { primary: '#5e6ad2', hover: '#4f5bd5', pressed: '#434cc2', bg: '#fafafb', card: '#ffffff', surfaceSoft: '#f4f5f7', border: '#e6e8ee', divider: '#e6e8ee', ink: '#111318' },
    dark: { primary: '#7c86ff', hover: '#9099ff', pressed: '#6772f0', bg: '#0c0d10', card: '#13151a', surfaceSoft: '#181b22', border: 'rgba(255,255,255,0.08)', divider: 'rgba(255,255,255,0.08)', ink: '#eef0f4' },
    radius: '10px',
    radiusSm: '7px'
  },
  gitlab: {
    light: { primary: '#2563eb', hover: '#1d4ed8', pressed: '#1e40af', bg: '#f6f8fa', card: '#ffffff', surfaceSoft: '#f0f3f6', border: '#d8dee4', divider: '#d8dee4', ink: '#1f2328' },
    dark: { primary: '#3b82f6', hover: '#58a6ff', pressed: '#2563eb', bg: '#0d1117', card: '#161b22', surfaceSoft: '#1c2128', border: '#30363d', divider: '#30363d', ink: '#e6edf3' },
    radius: '6px',
    radiusSm: '5px'
  },
  yunxiao: {
    light: { primary: '#1677ff', hover: '#4096ff', pressed: '#0958d9', bg: '#f4f6fa', card: '#ffffff', surfaceSoft: '#f7f9fc', border: '#e5e9f2', divider: '#e5e9f2', ink: '#151b26' },
    dark: { primary: '#3b82f6', hover: '#60a5fa', pressed: '#2563eb', bg: '#0b1120', card: '#111a2e', surfaceSoft: '#162038', border: '#1f2d47', divider: '#1f2d47', ink: '#f1f5f9' },
    radius: '10px',
    radiusSm: '7px'
  }
}

const themeOverrides = computed<GlobalThemeOverrides>(() => {
  const isDark = uiPrefs.theme === 'dark'
  const isCompact = uiPrefs.density === 'compact'
  const cfg = PALETTE[uiPrefs.style]
  const p = isDark ? cfg.dark : cfg.light
  return {
    common: {
      primaryColor: p.primary,
      primaryColorHover: p.hover,
      primaryColorPressed: p.pressed,
      primaryColorSuppl: p.hover,
      borderRadius: cfg.radius,
      borderRadiusSmall: cfg.radiusSm,
      fontFamily: 'Inter, -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", sans-serif',
      bodyColor: p.bg,
      cardColor: p.card,
      modalColor: p.card,
      popoverColor: p.card,
      tableColor: p.card,
      tableHeaderColor: p.surfaceSoft,
      borderColor: p.border,
      dividerColor: p.divider,
      textColorBase: p.ink
    },
    Card: {
      color: p.card,
      borderColor: p.border,
      borderRadius: cfg.radius,
      titleFontSize: isCompact ? '13.5px' : '14px',
      titleFontWeight: '600',
      paddingSmall: isCompact ? '10px 12px' : '14px 16px',
      paddingMedium: isCompact ? '12px 14px' : '16px 20px'
    },
    DataTable: {
      thColor: p.surfaceSoft,
      tdColor: p.card,
      tdColorHover: p.surfaceSoft,
      borderColor: p.border
    },
    Table: {
      thColor: p.surfaceSoft,
      tdColor: p.card,
      borderColor: p.border
    },
    Drawer: {
      color: p.card
    },
    Tag: { borderRadius: cfg.radiusSm },
    Button: { borderRadiusSmall: cfg.radiusSm, borderRadiusTiny: '5px', borderRadiusMedium: cfg.radiusSm },
    Input: { borderRadius: cfg.radiusSm },
    Select: { peers: { InternalSelection: { borderRadius: cfg.radiusSm } } }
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
