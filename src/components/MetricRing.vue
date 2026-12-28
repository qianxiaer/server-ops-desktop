<script setup lang="ts">
import { computed } from 'vue'

const props = withDefaults(
  defineProps<{
    value: number
    label: string
    subLabel?: string
  }>(),
  { subLabel: '' }
)

const clamped = computed(() => Math.min(100, Math.max(0, props.value || 0)))
const r = 30
const circ = 2 * Math.PI * r
const dashOffset = computed(() => circ * (1 - clamped.value / 100))
const strokeColor = computed(() => {
  if (clamped.value >= 85) return 'var(--danger)'
  if (clamped.value >= 70) return 'var(--warn)'
  return 'var(--accent)'
})
</script>

<template>
  <div class="ring-card">
    <svg width="74" height="74" viewBox="0 0 74 74">
      <circle cx="37" cy="37" :r="r" fill="none" stroke="var(--bg-hover)" stroke-width="6" />
      <circle
        cx="37"
        cy="37"
        :r="r"
        fill="none"
        :stroke="strokeColor"
        stroke-width="6"
        stroke-linecap="round"
        :stroke-dasharray="circ"
        :stroke-dashoffset="dashOffset"
        transform="rotate(-90 37 37)"
        style="transition: stroke-dashoffset 300ms ease"
      />
      <text x="37" y="41" text-anchor="middle" fill="var(--text-primary)" font-size="13" font-weight="600" class="tabular">
        {{ clamped.toFixed(0) }}%
      </text>
    </svg>
    <div class="ring-meta">
      <div class="ring-title">{{ label }}</div>
      <div class="ring-sub tabular">{{ subLabel || '实时' }}</div>
    </div>
  </div>
</template>

<style scoped>
.ring-card {
  display: flex;
  align-items: center;
  gap: 12px;
}
.ring-title {
  font-size: 13px;
  font-weight: 600;
  color: var(--text-primary);
}
.ring-sub {
  font-size: 11.5px;
  color: var(--text-secondary);
  margin-top: 2px;
}
</style>
