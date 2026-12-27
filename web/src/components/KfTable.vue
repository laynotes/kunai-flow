<script setup lang="ts">
import { useSlots, type VNodeChild } from 'vue'
import type { DataTableColumns } from 'naive-ui'

interface Col { title: string; key: string; width?: number | string; align?: 'left' | 'center' | 'right' }
const props = withDefaults(defineProps<{
  columns: Col[]
  data: any[]
  empty?: string
  clickable?: boolean
}>(), { empty: '暂无数据', clickable: false })
const emit = defineEmits<{ (e: 'rowClick', row: any): void }>()
const slots = useSlots()

const cols: DataTableColumns = props.columns.map(c => ({
  title: c.title,
  key: c.key,
  width: c.width,
  align: c.align,
  render: row => (slots[`cell-${c.key}`] ? slots[`cell-${c.key}`]!({ row }) : row[c.key]) as VNodeChild
}))
const rowKey = (row: any, idx: number) => row?.id ?? idx
const rowProps = (row: any) => ({
  style: props.clickable ? 'cursor:pointer' : '',
  onClick: () => props.clickable && emit('rowClick', row)
})
</script>

<template>
  <n-data-table :columns="cols" :data="data" :row-key="rowKey" :row-props="rowProps"
    size="small" :bordered="false" :single-line="false" :empty-description="empty" />
</template>
