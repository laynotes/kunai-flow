<script setup lang="ts">
import { computed, onMounted } from 'vue'
import { darkTheme, zhCN, dateZhCN, type GlobalThemeOverrides } from 'naive-ui'
import Shell from './Shell.vue'
import { uiPrefs, applyUiPrefs, type UiStyle } from './store'

onMounted(applyUiPrefs)

const activeTheme = computed(() => (uiPrefs.theme === 'dark' ? darkTheme : null))

interface ModePalette {
  primary: string
  hover: string
  pressed: string
  primarySoft: string
  primaryBorder: string
  bg: string
  card: string
  elevated: string
  surfaceSoft: string
  surfaceHover: string
  border: string
  borderStrong: string
  divider: string
  ink: string
  ink2: string
  muted: string
  info: string
  infoHover: string
  infoPressed: string
  infoBg: string
  infoBorder: string
  infoInk: string
  success: string
  successHover: string
  successPressed: string
  successBg: string
  successBorder: string
  successInk: string
  warn: string
  warnHover: string
  warnPressed: string
  warnBg: string
  warnBorder: string
  warnInk: string
  error: string
  errorHover: string
  errorPressed: string
  errorBg: string
  errorBorder: string
  errorInk: string
  tooltipBg: string
  tooltipInk: string
}

const PALETTE: Record<UiStyle, {
  light: ModePalette
  dark: ModePalette
  radius: string
  radiusSm: string
}> = {
  linear: {
    light: {
      primary: '#4f46e5', hover: '#4338ca', pressed: '#3730a3',
      primarySoft: 'rgba(79, 70, 229, 0.09)', primaryBorder: 'rgba(79, 70, 229, 0.28)',
      bg: '#fafafa', card: '#ffffff', elevated: '#ffffff', surfaceSoft: '#f4f4f6', surfaceHover: '#eceef1',
      border: '#eaecef', borderStrong: '#d4d7de', divider: '#eaecef',
      ink: '#111318', ink2: '#3b414c', muted: '#666c77',
      info: '#4f46e5', infoHover: '#4338ca', infoPressed: '#3730a3', infoBg: '#f4f4f6', infoBorder: '#e4e4e7', infoInk: '#3f3f46',
      success: '#059669', successHover: '#047857', successPressed: '#065f46', successBg: '#ecfdf5', successBorder: '#a7f3d0', successInk: '#047857',
      warn: '#d97706', warnHover: '#b45309', warnPressed: '#92400e', warnBg: '#fffbeb', warnBorder: '#fde68a', warnInk: '#b45309',
      error: '#dc2626', errorHover: '#b91c1c', errorPressed: '#991b1b', errorBg: '#fef2f2', errorBorder: '#fecaca', errorInk: '#b91c1c',
      tooltipBg: '#18181b', tooltipInk: '#fafafa'
    },
    dark: {
      primary: '#6366f1', hover: '#818cf8', pressed: '#4f46e5',
      primarySoft: 'rgba(99, 102, 241, 0.16)', primaryBorder: 'rgba(129, 140, 248, 0.38)',
      bg: '#09090b', card: '#111114', elevated: '#18181c', surfaceSoft: '#18181c', surfaceHover: '#222227',
      border: 'rgba(255,255,255,0.085)', borderStrong: 'rgba(255,255,255,0.16)', divider: 'rgba(255,255,255,0.085)',
      ink: '#f4f4f5', ink2: '#c9cbd2', muted: '#8b8f99',
      info: '#818cf8', infoHover: '#a5b4fc', infoPressed: '#6366f1', infoBg: 'rgba(255,255,255,0.08)', infoBorder: 'rgba(255,255,255,0.16)', infoInk: '#e4e4e7',
      success: '#10b981', successHover: '#34d399', successPressed: '#059669', successBg: 'rgba(16,185,129,0.14)', successBorder: 'rgba(16,185,129,0.34)', successInk: '#34d399',
      warn: '#f59e0b', warnHover: '#fbbf24', warnPressed: '#d97706', warnBg: 'rgba(245,158,11,0.14)', warnBorder: 'rgba(245,158,11,0.36)', warnInk: '#fbbf24',
      error: '#e11d48', errorHover: '#f43f5e', errorPressed: '#be123c', errorBg: 'rgba(244,63,94,0.14)', errorBorder: 'rgba(244,63,94,0.36)', errorInk: '#fb7185',
      tooltipBg: '#27272a', tooltipInk: '#f4f4f5'
    },
    radius: '10px',
    radiusSm: '7px'
  },
  gitlab: {
    light: {
      primary: '#0969da', hover: '#0550ae', pressed: '#033d8b',
      primarySoft: 'rgba(9, 105, 218, 0.09)', primaryBorder: 'rgba(9, 105, 218, 0.32)',
      bg: '#f6f8fa', card: '#ffffff', elevated: '#ffffff', surfaceSoft: '#f0f3f6', surfaceHover: '#e6ebf1',
      border: '#d0d7de', borderStrong: '#afb8c1', divider: '#d0d7de',
      ink: '#1f2328', ink2: '#424a53', muted: '#59636e',
      info: '#0969da', infoHover: '#0550ae', infoPressed: '#033d8b', infoBg: '#ddf4ff', infoBorder: '#80ccff', infoInk: '#0969da',
      success: '#1a7f37', successHover: '#116329', successPressed: '#0e4d20', successBg: '#dafbe1', successBorder: '#82e596', successInk: '#1a7f37',
      warn: '#d97706', warnHover: '#b45309', warnPressed: '#92400e', warnBg: '#fffbeb', warnBorder: '#fcd34d', warnInk: '#b45309',
      error: '#cf222e', errorHover: '#a40e26', errorPressed: '#82071e', errorBg: '#ffebe9', errorBorder: '#ff8182', errorInk: '#cf222e',
      tooltipBg: '#1f2328', tooltipInk: '#f6f8fa'
    },
    dark: {
      primary: '#2f81f7', hover: '#58a6ff', pressed: '#1f6feb',
      primarySoft: 'rgba(56, 139, 253, 0.14)', primaryBorder: 'rgba(56, 139, 253, 0.36)',
      bg: '#0d1117', card: '#161b22', elevated: '#1c2128', surfaceSoft: '#1c2128', surfaceHover: '#262c36',
      border: '#30363d', borderStrong: '#484f58', divider: '#30363d',
      ink: '#e6edf3', ink2: '#c9d1d9', muted: '#8b949e',
      info: '#3b82f6', infoHover: '#58a6ff', infoPressed: '#2563eb', infoBg: 'rgba(56,139,253,0.15)', infoBorder: 'rgba(56,139,253,0.38)', infoInk: '#79c0ff',
      success: '#2ea043', successHover: '#3fb950', successPressed: '#238636', successBg: 'rgba(46,160,67,0.15)', successBorder: 'rgba(46,160,67,0.36)', successInk: '#3fb950',
      warn: '#d29922', warnHover: '#e3b341', warnPressed: '#bb8009', warnBg: 'rgba(187,128,9,0.16)', warnBorder: 'rgba(187,128,9,0.38)', warnInk: '#e3b341',
      error: '#da3633', errorHover: '#f85149', errorPressed: '#b62324', errorBg: 'rgba(248,81,73,0.15)', errorBorder: 'rgba(248,81,73,0.38)', errorInk: '#ff7b72',
      tooltipBg: '#262c36', tooltipInk: '#e6edf3'
    },
    radius: '6px',
    radiusSm: '5px'
  },
  yunxiao: {
    light: {
      primary: '#1677ff', hover: '#4096ff', pressed: '#0958d9',
      primarySoft: 'rgba(22, 119, 255, 0.10)', primaryBorder: 'rgba(22, 119, 255, 0.28)',
      bg: '#f2f5fa', card: '#ffffff', elevated: '#ffffff', surfaceSoft: '#f6f8fc', surfaceHover: '#edf2f9',
      border: '#e3e8f2', borderStrong: '#c8d2e4', divider: '#e3e8f2',
      ink: '#151b26', ink2: '#3d4758', muted: '#647084',
      info: '#1677ff', infoHover: '#4096ff', infoPressed: '#0958d9', infoBg: '#eff6ff', infoBorder: '#bfdbfe', infoInk: '#1d4ed8',
      success: '#16a34a', successHover: '#15803d', successPressed: '#166534', successBg: '#f0fdf4', successBorder: '#bbf7d0', successInk: '#15803d',
      warn: '#d97706', warnHover: '#b45309', warnPressed: '#92400e', warnBg: '#fffbeb', warnBorder: '#fde68a', warnInk: '#b45309',
      error: '#dc2626', errorHover: '#b91c1c', errorPressed: '#991b1b', errorBg: '#fef2f2', errorBorder: '#fecaca', errorInk: '#dc2626',
      tooltipBg: '#0f172a', tooltipInk: '#f8fafc'
    },
    dark: {
      primary: '#3b82f6', hover: '#60a5fa', pressed: '#2563eb',
      primarySoft: 'rgba(59, 130, 246, 0.16)', primaryBorder: 'rgba(59, 130, 246, 0.38)',
      bg: '#0b1120', card: '#111a2e', elevated: '#162038', surfaceSoft: '#162038', surfaceHover: '#1d2945',
      border: '#1f2d47', borderStrong: '#2d4063', divider: '#1f2d47',
      ink: '#f1f5f9', ink2: '#cbd5e1', muted: '#94a3b8',
      info: '#3b82f6', infoHover: '#60a5fa', infoPressed: '#2563eb', infoBg: 'rgba(59,130,246,0.16)', infoBorder: 'rgba(59,130,246,0.38)', infoInk: '#60a5fa',
      success: '#22c55e', successHover: '#4ade80', successPressed: '#16a34a', successBg: 'rgba(34,197,94,0.14)', successBorder: 'rgba(34,197,94,0.34)', successInk: '#4ade80',
      warn: '#f59e0b', warnHover: '#fbbf24', warnPressed: '#d97706', warnBg: 'rgba(245,158,11,0.14)', warnBorder: 'rgba(245,158,11,0.36)', warnInk: '#fbbf24',
      error: '#dc2626', errorHover: '#ef4444', errorPressed: '#b91c1c', errorBg: 'rgba(239,68,68,0.15)', errorBorder: 'rgba(239,68,68,0.36)', errorInk: '#fb7185',
      tooltipBg: '#1d2945', tooltipInk: '#f1f5f9'
    },
    radius: '10px',
    radiusSm: '7px'
  }
}

const themeOverrides = computed<GlobalThemeOverrides>(() => {
  const isDark = uiPrefs.theme === 'dark'
  const isCompact = uiPrefs.density === 'compact'
  const isLinear = uiPrefs.style === 'linear'
  const cfg = PALETTE[uiPrefs.style]
  const p = isDark ? cfg.dark : cfg.light

  const shadowSm = isDark
    ? '0 2px 6px rgba(0, 0, 0, 0.4)'
    : '0 1px 2px rgba(15, 23, 42, 0.05)'
  const shadowOverlay = isDark
    ? '0 12px 32px rgba(0, 0, 0, 0.55), 0 2px 8px rgba(0, 0, 0, 0.35)'
    : '0 8px 24px rgba(15, 23, 42, 0.10), 0 2px 6px rgba(15, 23, 42, 0.05)'
  const shadowModal = isDark
    ? '0 24px 64px rgba(0, 0, 0, 0.65), 0 4px 16px rgba(0, 0, 0, 0.4)'
    : '0 20px 50px rgba(15, 23, 42, 0.16), 0 4px 12px rgba(15, 23, 42, 0.06)'

  const darkOrLightOnBright = isDark ? '#09090b' : '#ffffff'

  const buttonOverrides: GlobalThemeOverrides['Button'] = {
    borderRadiusSmall: cfg.radiusSm,
    borderRadiusTiny: '5px',
    borderRadiusMedium: cfg.radiusSm,
    borderHover: `1px solid ${p.borderStrong}`,
    textColorHover: p.ink,
    textColorWarning: darkOrLightOnBright,
    textColorHoverWarning: darkOrLightOnBright,
    textColorPressedWarning: darkOrLightOnBright,
    textColorFocusWarning: darkOrLightOnBright,
    textColorError: '#ffffff',
    textColorHoverError: '#ffffff',
    textColorPressedError: '#ffffff',
    textColorFocusError: '#ffffff',
    textColorSuccess: darkOrLightOnBright,
    textColorHoverSuccess: darkOrLightOnBright,
    textColorPressedSuccess: darkOrLightOnBright,
    textColorFocusSuccess: darkOrLightOnBright,
    textColorInfo: '#ffffff',
    textColorHoverInfo: '#ffffff',
    textColorPressedInfo: '#ffffff',
    textColorFocusInfo: '#ffffff',
    ...(isLinear
      ? isDark
        ? {
            colorPrimary: '#6366f1',
            colorHoverPrimary: '#818cf8',
            colorPressedPrimary: '#4f46e5',
            colorFocusPrimary: '#6366f1',
            borderPrimary: '1px solid #818cf8',
            borderHoverPrimary: '1px solid #a5b4fc',
            borderPressedPrimary: '1px solid #4f46e5',
            borderFocusPrimary: '1px solid #818cf8',
            textColorPrimary: '#ffffff',
            textColorHoverPrimary: '#ffffff',
            textColorPressedPrimary: '#ffffff',
            textColorFocusPrimary: '#ffffff'
          }
        : {
            colorPrimary: '#4f46e5',
            colorHoverPrimary: '#4338ca',
            colorPressedPrimary: '#3730a3',
            colorFocusPrimary: '#4f46e5',
            borderPrimary: '1px solid #4f46e5',
            borderHoverPrimary: '1px solid #4338ca',
            borderPressedPrimary: '1px solid #3730a3',
            borderFocusPrimary: '1px solid #4f46e5',
            textColorPrimary: '#ffffff',
            textColorHoverPrimary: '#ffffff',
            textColorPressedPrimary: '#ffffff',
            textColorFocusPrimary: '#ffffff'
          }
      : isDark
        ? {
            colorPrimary: uiPrefs.style === 'gitlab' ? '#1f6feb' : '#2563eb',
            colorHoverPrimary: uiPrefs.style === 'gitlab' ? '#388bfd' : '#3b82f6',
            colorPressedPrimary: uiPrefs.style === 'gitlab' ? '#1158c7' : '#1d4ed8',
            colorFocusPrimary: uiPrefs.style === 'gitlab' ? '#1f6feb' : '#2563eb',
            borderPrimary: `1px solid ${uiPrefs.style === 'gitlab' ? '#388bfd' : '#3b82f6'}`,
            borderHoverPrimary: `1px solid ${uiPrefs.style === 'gitlab' ? '#58a6ff' : '#60a5fa'}`,
            borderPressedPrimary: `1px solid ${uiPrefs.style === 'gitlab' ? '#1f6feb' : '#2563eb'}`,
            borderFocusPrimary: `1px solid ${uiPrefs.style === 'gitlab' ? '#58a6ff' : '#60a5fa'}`,
            textColorPrimary: '#ffffff',
            textColorHoverPrimary: '#ffffff',
            textColorPressedPrimary: '#ffffff',
            textColorFocusPrimary: '#ffffff'
          }
        : {})
  }

  return {
    common: {
      primaryColor: p.primary,
      primaryColorHover: p.hover,
      primaryColorPressed: p.pressed,
      primaryColorSuppl: p.hover,
      infoColor: p.info,
      infoColorHover: p.infoHover,
      infoColorPressed: p.infoPressed,
      infoColorSuppl: p.infoHover,
      successColor: p.success,
      successColorHover: p.successHover,
      successColorPressed: p.successPressed,
      successColorSuppl: p.successHover,
      warningColor: p.warn,
      warningColorHover: p.warnHover,
      warningColorPressed: p.warnPressed,
      warningColorSuppl: p.warnHover,
      errorColor: p.error,
      errorColorHover: p.errorHover,
      errorColorPressed: p.errorPressed,
      errorColorSuppl: p.errorHover,
      borderRadius: cfg.radius,
      borderRadiusSmall: cfg.radiusSm,
      fontFamily: 'Inter, -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", sans-serif',
      bodyColor: p.bg,
      cardColor: p.card,
      modalColor: p.card,
      popoverColor: p.elevated,
      tableColor: p.card,
      tableHeaderColor: p.surfaceSoft,
      actionColor: p.surfaceSoft,
      inputColor: p.card,
      tagColor: p.surfaceSoft,
      codeColor: p.surfaceSoft,
      hoverColor: p.surfaceHover,
      pressedColor: p.surfaceHover,
      borderColor: p.border,
      dividerColor: p.divider,
      textColorBase: p.ink,
      textColor1: p.ink,
      textColor2: p.ink2,
      textColor3: p.muted,
      placeholderColor: p.muted,
      closeIconColor: p.muted,
      closeIconColorHover: p.ink,
      closeColorHover: p.surfaceHover,
      boxShadow1: shadowSm,
      boxShadow2: shadowOverlay,
      boxShadow3: shadowModal
    },
    Alert: {
      borderRadius: cfg.radiusSm,
      padding: '10px 14px',
      fontSize: '12.5px',
      titleFontWeight: '600',
      color: p.surfaceSoft,
      border: `1px solid ${p.border}`,
      titleTextColor: p.ink,
      contentTextColor: p.ink2,
      colorInfo: p.infoBg,
      borderInfo: `1px solid ${p.infoBorder}`,
      iconColorInfo: p.infoInk,
      titleTextColorInfo: p.ink,
      contentTextColorInfo: p.ink2,
      closeIconColorInfo: p.muted,
      closeIconColorHoverInfo: p.ink,
      closeColorHoverInfo: p.surfaceHover,
      colorSuccess: p.successBg,
      borderSuccess: `1px solid ${p.successBorder}`,
      iconColorSuccess: p.successInk,
      titleTextColorSuccess: p.ink,
      contentTextColorSuccess: p.ink2,
      closeIconColorSuccess: p.muted,
      closeIconColorHoverSuccess: p.ink,
      closeColorHoverSuccess: p.surfaceHover,
      colorWarning: p.warnBg,
      borderWarning: `1px solid ${p.warnBorder}`,
      iconColorWarning: p.warnInk,
      titleTextColorWarning: p.ink,
      contentTextColorWarning: p.ink2,
      closeIconColorWarning: p.muted,
      closeIconColorHoverWarning: p.ink,
      closeColorHoverWarning: p.surfaceHover,
      colorError: p.errorBg,
      borderError: `1px solid ${p.errorBorder}`,
      iconColorError: p.errorInk,
      titleTextColorError: p.ink,
      contentTextColorError: p.ink2,
      closeIconColorError: p.muted,
      closeIconColorHoverError: p.ink,
      closeColorHoverError: p.surfaceHover
    },
    Message: {
      borderRadius: cfg.radius,
      padding: '9px 14px',
      fontSize: '13px',
      border: `1px solid ${p.borderStrong}`,
      color: p.elevated,
      colorInfo: p.elevated,
      colorSuccess: p.elevated,
      colorWarning: p.elevated,
      colorError: p.elevated,
      colorLoading: p.elevated,
      textColor: p.ink,
      textColorInfo: p.ink,
      textColorSuccess: p.ink,
      textColorWarning: p.ink,
      textColorError: p.ink,
      textColorLoading: p.ink,
      iconColorInfo: p.infoInk,
      iconColorSuccess: p.successInk,
      iconColorWarning: p.warnInk,
      iconColorError: p.errorInk,
      iconColorLoading: p.primary,
      boxShadow: shadowOverlay,
      boxShadowInfo: shadowOverlay,
      boxShadowSuccess: shadowOverlay,
      boxShadowWarning: shadowOverlay,
      boxShadowError: shadowOverlay,
      boxShadowLoading: shadowOverlay,
      closeIconColor: p.muted,
      closeIconColorHover: p.ink
    },
    Dialog: {
      color: p.card,
      border: `1px solid ${p.borderStrong}`,
      borderRadius: cfg.radius,
      titleTextColor: p.ink,
      textColor: p.ink2,
      titleFontSize: '15px',
      titleFontWeight: '600',
      fontSize: '13px',
      padding: '18px 20px',
      iconColorInfo: p.infoInk,
      iconColorSuccess: p.successInk,
      iconColorWarning: p.warnInk,
      iconColorError: p.errorInk,
      closeIconColor: p.muted,
      closeIconColorHover: p.ink,
      closeColorHover: p.surfaceHover,
      closeBorderRadius: cfg.radiusSm
    },
    Modal: {
      color: p.card,
      textColor: p.ink,
      boxShadow: shadowModal
    },
    Drawer: {
      color: p.card,
      textColor: p.ink,
      titleTextColor: p.ink,
      headerBorderBottom: `1px solid ${p.border}`,
      footerBorderTop: `1px solid ${p.border}`,
      closeIconColor: p.muted,
      closeIconColorHover: p.ink,
      closeColorHover: p.surfaceHover,
      closeBorderRadius: cfg.radiusSm
    },
    Popover: {
      color: p.elevated,
      textColor: p.ink,
      dividerColor: p.divider,
      borderRadius: cfg.radiusSm,
      boxShadow: shadowOverlay,
      fontSize: '12.5px'
    },
    Tooltip: {
      color: p.tooltipBg,
      textColor: p.tooltipInk,
      borderRadius: cfg.radiusSm,
      boxShadow: shadowOverlay,
      padding: '6px 10px'
    },
    Dropdown: {
      color: p.elevated,
      borderRadius: cfg.radiusSm,
      dividerColor: p.divider,
      optionTextColor: p.ink,
      optionTextColorHover: p.ink,
      optionTextColorActive: p.primary,
      optionColorHover: p.surfaceHover,
      optionColorActive: p.primarySoft,
      prefixColor: p.muted,
      suffixColor: p.muted,
      peers: {
        Popover: {
          color: p.elevated,
          boxShadow: shadowOverlay,
          borderRadius: cfg.radiusSm
        }
      }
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
    Tag: {
      borderRadius: cfg.radiusSm,
      color: p.surfaceSoft,
      textColor: p.ink2,
      border: `1px solid ${p.border}`,
      colorPrimary: p.primarySoft,
      textColorPrimary: p.primary,
      borderPrimary: `1px solid ${p.primaryBorder}`,
      colorInfo: p.infoBg,
      textColorInfo: p.infoInk,
      borderInfo: `1px solid ${p.infoBorder}`,
      colorSuccess: p.successBg,
      textColorSuccess: p.successInk,
      borderSuccess: `1px solid ${p.successBorder}`,
      colorWarning: p.warnBg,
      textColorWarning: p.warnInk,
      borderWarning: `1px solid ${p.warnBorder}`,
      colorError: p.errorBg,
      textColorError: p.errorInk,
      borderError: `1px solid ${p.errorBorder}`
    },
    Button: buttonOverrides,
    Tabs: {
      barColor: isLinear ? p.ink : p.primary,
      tabTextColorLine: p.muted,
      tabTextColorHoverLine: p.ink,
      tabTextColorActiveLine: isLinear ? p.ink : p.primary,
      tabTextColorBar: p.muted,
      tabTextColorHoverBar: p.ink,
      tabTextColorActiveBar: isLinear ? p.ink : p.primary,
      tabBorderColor: p.border,
      colorSegment: p.surfaceSoft,
      tabColorSegment: p.card,
      tabTextColorSegment: p.muted,
      tabTextColorActiveSegment: p.ink
    },
    Switch: {
      railColor: p.borderStrong,
      railColorActive: p.primary,
      buttonColor: '#ffffff'
    },
    Radio: {
      buttonColor: p.card,
      buttonColorActive: p.primarySoft,
      buttonTextColor: p.muted,
      buttonTextColorHover: p.ink,
      buttonTextColorActive: p.primary,
      buttonBorderColor: p.border,
      buttonBorderColorActive: p.primaryBorder,
      buttonBoxShadowFocus: 'none',
      buttonBoxShadowHover: 'none',
      dotColorActive: p.primary,
      boxShadowActive: `inset 0 0 0 1px ${p.primary}`
    },
    Checkbox: {
      border: `1px solid ${p.borderStrong}`,
      borderChecked: `1px solid ${p.primary}`,
      borderFocus: `1px solid ${p.primary}`,
      color: p.card,
      colorChecked: p.primary,
      checkMarkColor: '#ffffff'
    },
    Input: {
      borderRadius: cfg.radiusSm,
      color: p.card,
      colorFocus: p.card,
      border: `1px solid ${p.border}`,
      borderHover: `1px solid ${p.borderStrong}`,
      borderFocus: `1px solid ${p.primary}`,
      boxShadowFocus: `0 0 0 2px ${p.primarySoft}`
    },
    Select: {
      menuBoxShadow: shadowOverlay,
      peers: {
        InternalSelection: {
          borderRadius: cfg.radiusSm,
          color: p.card,
          colorActive: p.card,
          border: `1px solid ${p.border}`,
          borderHover: `1px solid ${p.borderStrong}`,
          borderActive: `1px solid ${p.primary}`,
          borderFocus: `1px solid ${p.primary}`,
          boxShadowActive: `0 0 0 2px ${p.primarySoft}`,
          boxShadowFocus: `0 0 0 2px ${p.primarySoft}`
        },
        InternalSelectMenu: {
          color: p.elevated,
          borderRadius: cfg.radiusSm,
          optionTextColor: p.ink,
          optionTextColorActive: p.primary,
          optionColorPending: p.surfaceHover,
          optionColorActive: p.primarySoft,
          optionColorActivePending: p.primarySoft,
          optionCheckColor: p.primary,
          actionDividerColor: p.divider
        }
      }
    }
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
