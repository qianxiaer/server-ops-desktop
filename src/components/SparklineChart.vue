<script setup lang="ts">
import { computed, ref } from 'vue'

interface SeriesPoint {
  label: string
  v1: number
  v2?: number
}

const props = withDefaults(
  defineProps<{
    points: SeriesPoint[]
    color?: string
    color2?: string
    maxY?: number
    unit?: string
    legend1?: string
    legend2?: string
    height?: number
  }>(),
  {
    color: '#2f81f7',
    color2: '#3fb950',
    unit: '%',
    height: 112,
  }
)

const width = 420
const padX = 8
const padY = 10
const hoverIdx = ref<number | null>(null)

const effectiveMax = computed(() => {
  if (props.maxY && props.maxY > 0) return props.maxY
  let max = 10
  for (const p of props.points) {
    if (p.v1 > max) max = p.v1
    if (p.v2 !== undefined && p.v2 > max) max = p.v2
  }
  return max * 1.15
})

function buildCoords(getter: (p: SeriesPoint) => number) {
  const n = props.points.length
  if (n === 0) return []
  const innerW = width - padX * 2
  const innerH = props.height - padY * 2
  const denom = Math.max(1, n - 1)
  return props.points.map((p, i) => {
    const x = n === 1 ? padX + innerW / 2 : padX + (i / denom) * innerW
    const ratio = Math.min(1, Math.max(0, getter(p) / effectiveMax.value))
    const y = padY + innerH * (1 - ratio)
    return { x, y, val: getter(p) }
  })
}

const coords1 = computed(() => buildCoords((p) => p.v1))
const coords2 = computed(() =>
  props.points.some((p) => p.v2 !== undefined) ? buildCoords((p) => p.v2 ?? 0) : []
)

function toPath(pts: { x: number; y: number }[]): string {
  if (pts.length === 0) return ''
  return pts.map((pt, i) => `${i === 0 ? 'M' : 'L'}${pt.x.toFixed(1)},${pt.y.toFixed(1)}`).join(' ')
}

function toArea(pts: { x: number; y: number }[]): string {
  if (pts.length === 0) return ''
  const base = props.height - padY
  return `${toPath(pts)} L${pts[pts.length - 1].x.toFixed(1)},${base} L${pts[0].x.toFixed(1)},${base} Z`
}

const path1 = computed(() => toPath(coords1.value))
const area1 = computed(() => toArea(coords1.value))
const path2 = computed(() => toPath(coords2.value))

const hovered = computed(() => {
  if (hoverIdx.value === null) return null
  return props.points[hoverIdx.value] ?? null
})

function onMouseMove(e: MouseEvent) {
  const el = e.currentTarget as SVGSVGElement
  const rect = el.getBoundingClientRect()
  if (!rect.width || props.points.length === 0) return
  const rel = (e.clientX - rect.left) / rect.width
  const idx = Math.round(rel * (props.points.length - 1))
  hoverIdx.value = Math.min(props.points.length - 1, Math.max(0, idx))
}
</script>

<template>
  <div class="spark-wrap">
    <div v-if="hovered" class="spark-tip tabular">
      <span>{{ hovered.label }}</span>
      <span :style="{ color }">{{ legend1 || '数值' }}: {{ hovered.v1.toFixed(1) }}{{ unit }}</span>
      <span v-if="hovered.v2 !== undefined" :style="{ color: color2 }">
        {{ legend2 || '次线' }}: {{ hovered.v2.toFixed(1) }}{{ unit }}
      </span>
    </div>
    <svg
      :viewBox="`0 0 ${width} ${height}`"
      preserveAspectRatio="none"
      class="spark-svg"
      @mousemove="onMouseMove"
      @mouseleave="hoverIdx = null"
    >
      <line
        :x1="padX"
        :x2="width - padX"
        :y1="height / 2"
        :y2="height / 2"
        stroke="rgba(139,148,158,0.14)"
        stroke-dasharray="3 3"
      />
      <path v-if="area1 && !coords2.length" :d="area1" :fill="color" fill-opacity="0.14" />
      <path v-if="path1" :d="path1" fill="none" :stroke="color" stroke-width="2" stroke-linejoin="round" />
      <path v-if="path2" :d="path2" fill="none" :stroke="color2" stroke-width="2" stroke-linejoin="round" />
      <circle
        v-if="hoverIdx !== null && coords1[hoverIdx]"
        :cx="coords1[hoverIdx].x"
        :cy="coords1[hoverIdx].y"
        r="3.5"
        :fill="color"
      />
      <circle
        v-if="hoverIdx !== null && coords2[hoverIdx]"
        :cx="coords2[hoverIdx].x"
        :cy="coords2[hoverIdx].y"
        r="3.5"
        :fill="color2"
      />
    </svg>
  </div>
</template>

<style scoped>
.spark-wrap {
  position: relative;
  width: 100%;
}
.spark-svg {
  width: 100%;
  height: 112px;
  display: block;
}
.spark-tip {
  position: absolute;
  top: 2px;
  right: 4px;
  display: flex;
  gap: 8px;
  font-size: 11px;
  background: rgba(13, 17, 23, 0.88);
  border: 1px solid var(--border-subtle);
  padding: 2px 7px;
  border-radius: 4px;
  pointer-events: none;
}
</style>
