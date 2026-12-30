<script lang="ts">
import type { Component } from 'vue'

export interface ContextMenuItem {
  key?: string
  label?: string
  description?: string
  icon?: Component
  shortcut?: string
  badge?: string
  checked?: boolean
  keepOpen?: boolean
  danger?: boolean
  disabled?: boolean
  divider?: boolean
  section?: string
  children?: ContextMenuItem[]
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
import { computed, nextTick, onUnmounted, ref, watch } from 'vue'
import { Check, ChevronRight } from 'lucide-vue-next'
import { notifyContextMenuOpened, registerContextMenu } from '../composables/useContextMenu'

const props = defineProps<{
  open: boolean
  x: number
  y: number
  items: ContextMenuItem[]
  title?: string
  subtitle?: string
}>()

const emit = defineEmits<{
  (e: 'close'): void
}>()

const menuId = Symbol('ContextMenu')
const unregister = registerContextMenu(menuId, () => {
  if (props.open) emit('close')
})

const menuRef = ref<HTMLElement | null>(null)
const subMenuRef = ref<HTMLElement | null>(null)
const posLeft = ref(0)
const posTop = ref(0)

const openSubIdx = ref<number | null>(null)
const subLeft = ref(0)
const subTop = ref(0)
const focusedRootIdx = ref<number>(-1)
const focusedSubIdx = ref<number>(-1)

let subOpenTimer: number | null = null
let subCloseTimer: number | null = null
let previousFocus: HTMLElement | null = null

const activeSubItems = computed(() => {
  if (openSubIdx.value === null) return []
  const item = props.items[openSubIdx.value]
  return item?.children ?? []
})

function isSelectable(item: ContextMenuItem | undefined): boolean {
  return Boolean(item && !item.divider && !item.section && !item.disabled)
}

function clearSubTimers() {
  if (subOpenTimer !== null) {
    window.clearTimeout(subOpenTimer)
    subOpenTimer = null
  }
  if (subCloseTimer !== null) {
    window.clearTimeout(subCloseTimer)
    subCloseTimer = null
  }
}

function updatePosition() {
  const vw = window.innerWidth
  const vh = window.innerHeight
  const el = menuRef.value
  const w = el ? el.offsetWidth : 220
  const h = el ? el.offsetHeight : 260
  const pad = 8

  let left = props.x
  let top = props.y
  if (left + w + pad > vw) {
    left = props.x - w
  }
  if (top + h + pad > vh) {
    top = props.y - h
  }
  posLeft.value = Math.min(Math.max(pad, left), Math.max(pad, vw - w - pad))
  posTop.value = Math.min(Math.max(pad, top), Math.max(pad, vh - h - pad))
}

function updateSubPosition(parentIdx: number) {
  const rootEl = menuRef.value
  const subEl = subMenuRef.value
  if (!rootEl || !subEl) return
  const trigger = rootEl.querySelector<HTMLElement>(`[data-ctx-idx="${parentIdx}"]`)
  if (!trigger) return

  const rect = trigger.getBoundingClientRect()
  const vw = window.innerWidth
  const vh = window.innerHeight
  const subW = subEl.offsetWidth || 196
  const subH = subEl.offsetHeight || 160
  const pad = 8

  let left = rect.right - 2
  if (left + subW + pad > vw) {
    left = rect.left - subW + 2
  }
  let top = rect.top - 5
  if (top + subH + pad > vh) {
    top = Math.max(pad, vh - subH - pad)
  }
  subLeft.value = Math.min(Math.max(pad, left), Math.max(pad, vw - subW - pad))
  subTop.value = Math.max(pad, top)
}

function focusItemDom(container: HTMLElement | null, idx: number, attr: string) {
  if (!container || idx < 0) return
  const btn = container.querySelector<HTMLElement>(`[${attr}="${idx}"]`)
  btn?.focus({ preventScroll: true })
}

function nextSelectableIndex(list: ContextMenuItem[], from: number, step: 1 | -1): number {
  const len = list.length
  if (len === 0) return -1
  for (let offset = 1; offset <= len; offset++) {
    const idx = (from + step * offset + len) % len
    if (isSelectable(list[idx])) return idx
  }
  return -1
}

function firstSelectableIndex(list: ContextMenuItem[]): number {
  return list.findIndex((item) => isSelectable(item))
}

function lastSelectableIndex(list: ContextMenuItem[]): number {
  for (let i = list.length - 1; i >= 0; i--) {
    if (isSelectable(list[i])) return i
  }
  return -1
}

function openSubmenuAt(idx: number, focusFirst = false) {
  const item = props.items[idx]
  if (!item || item.disabled || !item.children?.length) return
  openSubIdx.value = idx
  focusedSubIdx.value = focusFirst ? firstSelectableIndex(item.children) : -1
  void nextTick(() => {
    updateSubPosition(idx)
    if (focusFirst && focusedSubIdx.value >= 0) {
      focusItemDom(subMenuRef.value, focusedSubIdx.value, 'data-sub-idx')
    }
  })
}

function closeSubmenu(restoreParentFocus = false) {
  const prevIdx = openSubIdx.value
  openSubIdx.value = null
  focusedSubIdx.value = -1
  if (restoreParentFocus && prevIdx !== null) {
    focusedRootIdx.value = prevIdx
    focusItemDom(menuRef.value, prevIdx, 'data-ctx-idx')
  }
}

function onRootItemEnter(idx: number, item: ContextMenuItem) {
  clearSubTimers()
  focusedRootIdx.value = isSelectable(item) ? idx : focusedRootIdx.value
  if (item.disabled || !item.children?.length) {
    if (openSubIdx.value !== null) {
      subCloseTimer = window.setTimeout(() => {
        openSubIdx.value = null
        focusedSubIdx.value = -1
      }, 150)
    }
    return
  }
  if (openSubIdx.value === idx) return
  subOpenTimer = window.setTimeout(() => {
    openSubmenuAt(idx, false)
  }, 100)
}

function onRootMouseLeave() {
  if (openSubIdx.value === null) return
  clearSubTimers()
  subCloseTimer = window.setTimeout(() => {
    openSubIdx.value = null
    focusedSubIdx.value = -1
  }, 180)
}

function onSubMouseEnter() {
  clearSubTimers()
}

function onSubMouseLeave() {
  clearSubTimers()
  subCloseTimer = window.setTimeout(() => {
    openSubIdx.value = null
    focusedSubIdx.value = -1
  }, 180)
}

function handleOutsideMouseDown(ev: MouseEvent) {
  if (!props.open) return
  const target = ev.target as Node | null
  if (target) {
    if (menuRef.value?.contains(target)) return
    if (subMenuRef.value?.contains(target)) return
  }
  emit('close')
}

function handleKeyDown(ev: KeyboardEvent) {
  if (!props.open) return

  if (ev.key === 'Tab') {
    emit('close')
    return
  }

  if (ev.key === 'Escape') {
    ev.preventDefault()
    ev.stopPropagation()
    if (openSubIdx.value !== null && focusedSubIdx.value >= 0) {
      closeSubmenu(true)
    } else {
      emit('close')
    }
    return
  }

  const inSub = openSubIdx.value !== null && focusedSubIdx.value >= 0
  const list = inSub ? activeSubItems.value : props.items
  const curIdx = inSub ? focusedSubIdx.value : focusedRootIdx.value

  if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
    ev.preventDefault()
    const step = ev.key === 'ArrowDown' ? 1 : -1
    const base = curIdx >= 0 ? curIdx : ev.key === 'ArrowDown' ? -1 : 0
    const next = nextSelectableIndex(list, base, step)
    if (next >= 0) {
      if (inSub) {
        focusedSubIdx.value = next
        focusItemDom(subMenuRef.value, next, 'data-sub-idx')
      } else {
        focusedRootIdx.value = next
        focusItemDom(menuRef.value, next, 'data-ctx-idx')
      }
    }
    return
  }

  if (ev.key === 'Home' || ev.key === 'End') {
    ev.preventDefault()
    const next = ev.key === 'Home' ? firstSelectableIndex(list) : lastSelectableIndex(list)
    if (next >= 0) {
      if (inSub) {
        focusedSubIdx.value = next
        focusItemDom(subMenuRef.value, next, 'data-sub-idx')
      } else {
        focusedRootIdx.value = next
        focusItemDom(menuRef.value, next, 'data-ctx-idx')
      }
    }
    return
  }

  if (ev.key === 'ArrowRight' && !inSub && focusedRootIdx.value >= 0) {
    const item = props.items[focusedRootIdx.value]
    if (item && !item.disabled && item.children?.length) {
      ev.preventDefault()
      openSubmenuAt(focusedRootIdx.value, true)
    }
    return
  }

  if (ev.key === 'ArrowLeft' && inSub) {
    ev.preventDefault()
    closeSubmenu(true)
    return
  }

  if ((ev.key === 'Enter' || ev.key === ' ') && curIdx >= 0) {
    const item = list[curIdx]
    if (item && isSelectable(item)) {
      ev.preventDefault()
      if (!inSub && item.children?.length) {
        openSubmenuAt(curIdx, true)
      } else {
        onItemClick(item)
      }
    }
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
  ([isOpen], prev) => {
    const wasOpen = prev?.[0] ?? false
    if (isOpen) {
      notifyContextMenuOpened(menuId)
      if (!wasOpen) {
        previousFocus = document.activeElement as HTMLElement | null
      }
      openSubIdx.value = null
      focusedRootIdx.value = -1
      focusedSubIdx.value = -1
      posLeft.value = props.x
      posTop.value = props.y
      void nextTick(() => {
        updatePosition()
        menuRef.value?.focus({ preventScroll: true })
      })
      addListeners()
    } else {
      clearSubTimers()
      openSubIdx.value = null
      focusedRootIdx.value = -1
      focusedSubIdx.value = -1
      removeListeners()
      if (wasOpen && previousFocus) {
        const active = document.activeElement
        if (!active || menuRef.value?.contains(active) || subMenuRef.value?.contains(active) || active === document.body) {
          previousFocus.focus({ preventScroll: true })
        }
        previousFocus = null
      }
    }
  },
  { immediate: true }
)

onUnmounted(() => {
  clearSubTimers()
  removeListeners()
  unregister()
})

function onItemClick(item: ContextMenuItem, idx?: number) {
  if (item.disabled || item.divider || item.section) return
  if (item.children?.length && idx !== undefined) {
    clearSubTimers()
    openSubmenuAt(idx, false)
    return
  }
  if (!item.keepOpen) {
    emit('close')
  }
  item.action?.()
}
</script>

<template>
  <Teleport to="body">
    <Transition name="ctx-pop">
      <div
        v-if="open"
        ref="menuRef"
        role="menu"
        tabindex="-1"
        :aria-label="title || '上下文菜单'"
        class="ctx-menu"
        :style="{ left: `${posLeft}px`, top: `${posTop}px` }"
        @mouseleave="onRootMouseLeave"
        @contextmenu.prevent.stop
      >
        <div v-if="title || subtitle" class="ctx-header">
          <div v-if="title" class="ctx-title">{{ title }}</div>
          <div v-if="subtitle" class="ctx-subtitle mono">{{ subtitle }}</div>
        </div>
        <template v-for="(item, idx) in items" :key="item.key || `i-${idx}`">
          <hr v-if="item.divider" class="ctx-divider" aria-hidden="true" />
          <div v-else-if="item.section" class="ctx-section" role="presentation">{{ item.section }}</div>
          <button
            v-else
            type="button"
            :data-ctx-idx="idx"
            :role="item.checked !== undefined ? 'menuitemcheckbox' : 'menuitem'"
            :aria-checked="item.checked !== undefined ? Boolean(item.checked) : undefined"
            :aria-haspopup="item.children?.length ? 'menu' : undefined"
            :aria-expanded="item.children?.length ? openSubIdx === idx : undefined"
            class="ctx-item"
            :class="{
              danger: item.danger,
              disabled: item.disabled,
              active: openSubIdx === idx,
              'has-desc': Boolean(item.description),
            }"
            :disabled="item.disabled"
            @mouseenter="onRootItemEnter(idx, item)"
            @click="onItemClick(item, idx)"
          >
            <span class="ctx-ico">
              <Check v-if="item.checked === true" :size="13" style="color: var(--accent)" />
              <component :is="item.icon" v-else-if="item.icon" :size="13" />
            </span>
            <span class="ctx-content">
              <span class="ctx-label">{{ item.label }}</span>
              <span v-if="item.description" class="ctx-desc">{{ item.description }}</span>
            </span>
            <span v-if="item.badge" class="ctx-badge">{{ item.badge }}</span>
            <span v-else-if="item.shortcut" class="ctx-shortcut mono" aria-hidden="true">{{ item.shortcut }}</span>
            <ChevronRight v-if="item.children?.length" :size="13" class="ctx-arrow" aria-hidden="true" />
          </button>
        </template>
      </div>
    </Transition>

    <Transition name="ctx-pop">
      <div
        v-if="open && openSubIdx !== null && activeSubItems.length > 0"
        ref="subMenuRef"
        role="menu"
        tabindex="-1"
        class="ctx-menu ctx-submenu"
        :style="{ left: `${subLeft}px`, top: `${subTop}px` }"
        @mouseenter="onSubMouseEnter"
        @mouseleave="onSubMouseLeave"
        @contextmenu.prevent.stop
      >
        <template v-for="(sub, sIdx) in activeSubItems" :key="sub.key || `s-${sIdx}`">
          <hr v-if="sub.divider" class="ctx-divider" aria-hidden="true" />
          <div v-else-if="sub.section" class="ctx-section" role="presentation">{{ sub.section }}</div>
          <button
            v-else
            type="button"
            :data-sub-idx="sIdx"
            :role="sub.checked !== undefined ? 'menuitemcheckbox' : 'menuitem'"
            :aria-checked="sub.checked !== undefined ? Boolean(sub.checked) : undefined"
            class="ctx-item"
            :class="{ danger: sub.danger, disabled: sub.disabled, 'has-desc': Boolean(sub.description) }"
            :disabled="sub.disabled"
            @mouseenter="focusedSubIdx = isSelectable(sub) ? sIdx : focusedSubIdx"
            @click="onItemClick(sub)"
          >
            <span class="ctx-ico">
              <Check v-if="sub.checked === true" :size="13" style="color: var(--accent)" />
              <component :is="sub.icon" v-else-if="sub.icon" :size="13" />
            </span>
            <span class="ctx-content">
              <span class="ctx-label">{{ sub.label }}</span>
              <span v-if="sub.description" class="ctx-desc">{{ sub.description }}</span>
            </span>
            <span v-if="sub.badge" class="ctx-badge">{{ sub.badge }}</span>
            <span v-else-if="sub.shortcut" class="ctx-shortcut mono" aria-hidden="true">{{ sub.shortcut }}</span>
          </button>
        </template>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped>
.ctx-menu {
  position: fixed;
  z-index: 9999;
  min-width: 204px;
  max-width: 300px;
  padding: 5px;
  border-radius: 10px;
  background: rgba(28, 34, 43, 0.95);
  backdrop-filter: blur(12px);
  border: 1px solid var(--border-strong);
  box-shadow:
    0 14px 36px rgba(0, 0, 0, 0.56),
    inset 0 1px 0 rgba(255, 255, 255, 0.04);
  display: flex;
  flex-direction: column;
  gap: 2px;
  user-select: none;
  outline: none;
  transform-origin: top left;
}

.ctx-submenu {
  z-index: 10000;
  min-width: 186px;
}

.ctx-header {
  padding: 5px 8px 6px;
  margin-bottom: 2px;
  border-bottom: 1px solid var(--border-subtle);
  display: flex;
  flex-direction: column;
  gap: 1px;
}

.ctx-title {
  font-size: 11.5px;
  font-weight: 600;
  color: var(--text-primary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.ctx-subtitle {
  font-size: 10.5px;
  color: var(--text-muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.ctx-section {
  padding: 4px 8px 2px;
  font-size: 10.5px;
  font-weight: 600;
  color: var(--text-muted);
  letter-spacing: 0.02em;
}

.ctx-divider {
  width: calc(100% - 8px);
  height: 1px;
  margin: 3px 4px;
  border: none;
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
  outline: none;
  transition: background 110ms ease, color 110ms ease;
}

.ctx-item.has-desc {
  align-items: flex-start;
}

.ctx-item:hover:not(:disabled),
.ctx-item:focus-visible:not(:disabled),
.ctx-item.active:not(:disabled) {
  background: var(--accent-soft);
  color: var(--text-primary);
}

.ctx-item.danger {
  color: var(--danger);
}

.ctx-item.danger:hover:not(:disabled),
.ctx-item.danger:focus-visible:not(:disabled) {
  background: var(--danger-soft);
}

.ctx-item:disabled,
.ctx-item.disabled {
  opacity: 0.42;
  cursor: not-allowed;
}

.ctx-ico {
  width: 16px;
  height: 16px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  color: var(--text-secondary);
}

.ctx-item.danger .ctx-ico {
  color: var(--danger);
}

.ctx-content {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
}

.ctx-label {
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.ctx-desc {
  font-size: 10.5px;
  color: var(--text-muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.ctx-badge {
  font-size: 10.5px;
  padding: 0 5px;
  border-radius: 999px;
  color: var(--text-secondary);
  background: rgba(139, 148, 158, 0.14);
}

.ctx-shortcut {
  font-size: 11px;
  color: var(--text-muted);
  margin-left: 10px;
}

.ctx-arrow {
  color: var(--text-muted);
  flex-shrink: 0;
}

.ctx-pop-enter-active {
  transition: opacity 110ms ease, transform 110ms cubic-bezier(0.22, 1, 0.36, 1);
}

.ctx-pop-leave-active {
  transition: opacity 80ms ease;
}

.ctx-pop-enter-from {
  opacity: 0;
  transform: translateY(-4px) scale(0.98);
}

.ctx-pop-leave-to {
  opacity: 0;
}

@media (prefers-reduced-motion: reduce) {
  .ctx-pop-enter-active,
  .ctx-pop-leave-active {
    transition: none;
  }
  .ctx-pop-enter-from {
    transform: none;
  }
}
</style>
