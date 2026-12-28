<script lang="ts">
import type { Component } from 'vue'

export interface ContextMenuItem {
  key?: string
  label?: string
  icon?: Component
  shortcut?: string
  danger?: boolean
  disabled?: boolean
  divider?: boolean
  action?: () => void
}

/** 计算「···」按钮弹出位置，使其贴紧按钮左下角对齐。 */
export function menuAnchorFromEvent(ev: MouseEvent): { x: number; y: number } {
  const el = ev.currentTarget as HTMLElement | null
  if (el && el.getBoundingClientRect) {
    const rect = el.getBoundingClientRect()
    return { x: rect.left, y: rect.bottom + 4 }
  }
  return { x: ev.clientX, y: ev.clientY }
}
</script>

<script setup lang="ts">
import { nextTick, onUnmounted, ref, watch } from 'vue'

const props = defineProps<{
  open: boolean
  x: number
  y: number
  items: ContextMenuItem[]
  title?: string
}>()

const emit = defineEmits<{
  (e: 'close'): void
}>()

const menuRef = ref<HTMLElement | null>(null)
const posLeft = ref(0)
const posTop = ref(0)

function updatePosition() {
  const vw = window.innerWidth
  const vh = window.innerHeight
  const el = menuRef.value
  const w = el ? el.offsetWidth : 210
  const h = el ? el.offsetHeight : 260
  const pad = 8

  let left = props.x
  let top = props.y
  if (left + w + pad > vw) {
    left = Math.max(pad, vw - w - pad)
  }
  if (top + h + pad > vh) {
    top = Math.max(pad, vh - h - pad)
  }
  posLeft.value = Math.max(pad, left)
  posTop.value = Math.max(pad, top)
}

function handleOutsideMouseDown(ev: MouseEvent) {
  if (!props.open) return
  const target = ev.target as Node | null
  if (menuRef.value && target && menuRef.value.contains(target)) return
  emit('close')
}

function handleKeyDown(ev: KeyboardEvent) {
  if (props.open && ev.key === 'Escape') {
    ev.preventDefault()
    emit('close')
  }
}

function handleScrollOrResize() {
  if (props.open) emit('close')
}

function addListeners() {
  window.addEventListener('mousedown', handleOutsideMouseDown, true)
  window.addEventListener('keydown', handleKeyDown, true)
  window.addEventListener('scroll', handleScrollOrResize, true)
  window.addEventListener('resize', handleScrollOrResize)
}

function removeListeners() {
  window.removeEventListener('mousedown', handleOutsideMouseDown, true)
  window.removeEventListener('keydown', handleKeyDown, true)
  window.removeEventListener('scroll', handleScrollOrResize, true)
  window.removeEventListener('resize', handleScrollOrResize)
}

watch(
  () => [props.open, props.x, props.y, props.items.length] as const,
  ([isOpen]) => {
    if (isOpen) {
      posLeft.value = props.x
      posTop.value = props.y
      nextTick(() => {
        updatePosition()
      })
      addListeners()
    } else {
      removeListeners()
    }
  },
  { immediate: true }
)

onUnmounted(() => {
  removeListeners()
})

function onItemClick(item: ContextMenuItem) {
  if (item.disabled || item.divider) return
  emit('close')
  item.action?.()
}
</script>

<template>
  <Teleport to="body">
    <div
      v-if="open"
      ref="menuRef"
      class="ctx-menu"
      :style="{ left: `${posLeft}px`, top: `${posTop}px` }"
      @contextmenu.prevent.stop
    >
      <div v-if="title" class="ctx-title">{{ title }}</div>
      <template v-for="(item, idx) in items" :key="item.key || `i-${idx}`">
        <div v-if="item.divider" class="ctx-divider" />
        <button
          v-else
          type="button"
          class="ctx-item"
          :class="{ danger: item.danger, disabled: item.disabled }"
          :disabled="item.disabled"
          @click="onItemClick(item)"
        >
          <span class="ctx-ico">
            <component :is="item.icon" v-if="item.icon" :size="13" />
          </span>
          <span class="ctx-label">{{ item.label }}</span>
          <span v-if="item.shortcut" class="ctx-shortcut mono">{{ item.shortcut }}</span>
        </button>
      </template>
    </div>
  </Teleport>
</template>

<style scoped>
.ctx-menu {
  position: fixed;
  z-index: 9999;
  min-width: 196px;
  max-width: 280px;
  padding: 5px;
  border-radius: var(--radius-md);
  background: var(--bg-elevated);
  border: 1px solid var(--border-strong);
  box-shadow: 0 10px 28px rgba(0, 0, 0, 0.52);
  display: flex;
  flex-direction: column;
  gap: 2px;
  user-select: none;
}

.ctx-title {
  padding: 4px 8px 5px;
  margin-bottom: 2px;
  border-bottom: 1px solid var(--border-subtle);
  font-size: 11px;
  font-weight: 600;
  color: var(--text-muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.ctx-divider {
  height: 1px;
  margin: 3px 4px;
  background: var(--border-subtle);
}

.ctx-item {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  padding: 6px 8px;
  border: none;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-primary);
  font-size: 12.5px;
  text-align: left;
  transition: background 120ms ease, color 120ms ease;
}

.ctx-item:hover:not(:disabled) {
  background: var(--accent-soft);
  color: var(--text-primary);
}

.ctx-item.danger {
  color: var(--danger);
}

.ctx-item.danger:hover:not(:disabled) {
  background: var(--danger-soft);
}

.ctx-item:disabled,
.ctx-item.disabled {
  opacity: 0.42;
  cursor: not-allowed;
}

.ctx-ico {
  width: 15px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  color: var(--text-secondary);
}

.ctx-item.danger .ctx-ico {
  color: var(--danger);
}

.ctx-label {
  flex: 1;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.ctx-shortcut {
  font-size: 11px;
  color: var(--text-muted);
  margin-left: 10px;
}
</style>
