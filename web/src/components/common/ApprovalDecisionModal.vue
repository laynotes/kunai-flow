<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useMessage } from 'naive-ui'
import { Check, X } from 'lucide-vue-next'

const props = withDefaults(defineProps<{
  show: boolean
  mode: 'approve' | 'reject'
  title: string
  subtitle?: string
  kind?: 'workflow' | 'deployment'
  meta?: Array<{ label: string; value: string }>
  loading?: boolean
}>(), {
  subtitle: '',
  kind: 'workflow',
  meta: () => [],
  loading: false
})

const emit = defineEmits<{
  (e: 'update:show', v: boolean): void
  (e: 'confirm', comment: string): void
}>()

const message = useMessage()
const comment = ref('')

const presets = computed(() => props.mode === 'approve'
  ? ['已核对构建产物，同意放行', '验证通过，准予发布', '已知晓变更风险，同意继续']
  : ['请先补充验证后再提审', '暂缓发布，待变更窗口', '产物或配置检查未通过']
)

watch(() => props.show, (v) => {
  if (v) comment.value = ''
})

function close() {
  emit('update:show', false)
}

function submit() {
  const c = comment.value.trim()
  if (props.mode === 'reject' && !c) {
    message.warning('请填写拒绝原因，便于发起人排查和留档')
    return
  }
  emit('confirm', c)
}
</script>

<template>
  <n-modal :show="show" style="width: 480px; max-width: 94vw" @update:show="(v: boolean) => emit('update:show', v)">
    <n-card
      :title="mode === 'approve' ? '批准通过' : '拒绝审批'"
      :bordered="false"
      size="small"
    >
      <div class="adm-target">
        <div class="adm-target-top">
          <n-tag size="tiny" :bordered="false" :type="kind === 'deployment' ? 'info' : 'primary'">
            {{ kind === 'deployment' ? '环境部署审批' : '工作流节点审批' }}
          </n-tag>
          <span class="adm-title">{{ title }}</span>
        </div>
        <div v-if="subtitle" class="kf-muted" style="margin-top:4px">{{ subtitle }}</div>
        <div v-if="meta.length" class="adm-meta-grid">
          <div v-for="m in meta" :key="m.label" class="adm-meta-item">
            <span class="kf-muted">{{ m.label }}</span>
            <span class="adm-meta-val">{{ m.value || '—' }}</span>
          </div>
        </div>
      </div>

      <div style="margin-top:12px">
        <div class="adm-label">
          <span>{{ mode === 'approve' ? '审批意见（选填）' : '拒绝原因（必填）' }}</span>
          <span v-if="mode === 'reject'" class="adm-req">*</span>
        </div>
        <n-input
          v-model:value="comment"
          type="textarea"
          :rows="3"
          maxlength="500"
          show-count
          :placeholder="mode === 'approve' ? '可填写核验说明，如：已核对制品 SHA 与变更清单' : '请说明拒绝原因，例如需要补充的测试或配置问题'"
        />
        <div class="adm-presets">
          <button
            v-for="p in presets"
            :key="p"
            type="button"
            class="adm-chip"
            @click="comment = p"
          >
            {{ p }}
          </button>
        </div>
      </div>

      <template #footer>
        <div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" :disabled="loading" @click="close">取消</n-button>
          <n-button
            size="small"
            :type="mode === 'approve' ? 'primary' : 'error'"
            :loading="loading"
            @click="submit"
          >
            <template #icon>
              <Check v-if="mode === 'approve'" :size="14" :stroke-width="2.2" />
              <X v-else :size="14" :stroke-width="2.2" />
            </template>
            {{ mode === 'approve' ? '确认批准通过' : '确认拒绝' }}
          </n-button>
        </div>
      </template>
    </n-card>
  </n-modal>
</template>

<style scoped>
.adm-target {
  padding: 10px 12px;
  border-radius: var(--kf-radius-sm);
  background: var(--kf-surface-soft);
  border: 1px solid var(--kf-border);
}
.adm-target-top {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.adm-title {
  font-size: 13.5px;
  font-weight: 600;
  color: var(--kf-ink);
}
.adm-meta-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 6px 12px;
  margin-top: 8px;
  padding-top: 8px;
  border-top: 1px dashed var(--kf-border);
}
.adm-meta-item {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  min-width: 0;
}
.adm-meta-val {
  color: var(--kf-ink-2);
  font-weight: 500;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.adm-label {
  font-size: 12px;
  font-weight: 600;
  color: var(--kf-ink-2);
  margin-bottom: 6px;
}
.adm-req {
  color: var(--kf-danger-ink);
  margin-left: 3px;
}
.adm-presets {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin-top: 8px;
}
.adm-chip {
  padding: 3px 9px;
  border-radius: 999px;
  border: 1px solid var(--kf-border);
  background: var(--kf-surface);
  color: var(--kf-muted);
  font-size: 11.5px;
  cursor: pointer;
  transition: border-color 0.14s ease, color 0.14s ease, background-color 0.14s ease;
}
.adm-chip:hover {
  border-color: var(--kf-primary-border);
  color: var(--kf-primary);
  background: var(--kf-primary-soft);
}
</style>
