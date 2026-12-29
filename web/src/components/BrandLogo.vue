<script setup lang="ts">
withDefaults(defineProps<{ size?: number }>(), { size: 18 })
</script>

<template>
  <svg :width="size" :height="size" viewBox="0 0 24 24" fill="none" xmlns="http://www.w3.org/2000/svg" aria-hidden="true">
    <path d="M3.5 14.6C6.1 8.1 11.4 4.4 20.5 4C16.8 8.1 14.9 11.3 14.1 14.2C10.7 13.1 7.1 13.5 3.5 14.6Z" fill="currentColor" />
    <path d="M5.6 19.1C9.5 16.3 14.1 15.1 19.6 13.3C16.5 17.7 12.1 20.1 5.6 19.1Z" fill="currentColor" fill-opacity="0.72" />
    <circle cx="19.2" cy="18.2" r="1.75" fill="currentColor" />
  </svg>
</template>
