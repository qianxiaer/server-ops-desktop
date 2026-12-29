#!/usr/bin/env node
// 生成占位应用图标（src-tauri/icons/ 下 4 个文件）。
//
// 背景：仓库由 Gitea 迁移到 GitHub 时图标二进制未随文本快照迁移，
// GitHub 上缺 src-tauri/icons/ 会导致 tauri build 失败。
// 本脚本用纯 Node（zlib 内置）画一个与界面同色系的服务器机箱占位图标，
// 发版 workflow 在图标缺失时自动调用；alex 本机补传真实图标后，
// workflow 检测到图标已存在便不再生成，本脚本默认也不覆盖已有文件
// （确要重新生成占位图时加 --force）。

import { deflateSync } from 'node:zlib'
import { existsSync, mkdirSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const iconDir = join(root, 'src-tauri', 'icons')
const force = process.argv.includes('--force')

// ---- PNG 编码（RGBA，逐行 filter=0） ----
const CRC_TABLE = (() => {
  const table = new Int32Array(256)
  for (let n = 0; n < 256; n++) {
    let c = n
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1
    table[n] = c
  }
  return table
})()

function crc32(buf) {
  let c = 0xffffffff
  for (const b of buf) c = CRC_TABLE[(c ^ b) & 0xff] ^ (c >>> 8)
  return (c ^ 0xffffffff) >>> 0
}

function pngChunk(type, data) {
  const len = Buffer.alloc(4)
  len.writeUInt32BE(data.length)
  const body = Buffer.concat([Buffer.from(type, 'ascii'), data])
  const crc = Buffer.alloc(4)
  crc.writeUInt32BE(crc32(body))
  return Buffer.concat([len, body, crc])
}

function encodePng(size, rgba) {
  const ihdr = Buffer.alloc(13)
  ihdr.writeUInt32BE(size, 0)
  ihdr.writeUInt32BE(size, 4)
  ihdr[8] = 8 // bit depth
  ihdr[9] = 6 // color type RGBA
  const raw = Buffer.alloc(size * (size * 4 + 1))
  for (let y = 0; y < size; y++) {
    raw[y * (size * 4 + 1)] = 0
    rgba.copy(raw, y * (size * 4 + 1) + 1, y * size * 4, (y + 1) * size * 4)
  }
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', deflateSync(raw, { level: 9 })),
    pngChunk('IEND', Buffer.alloc(0)),
  ])
}

// ---- 绘图：深色圆角底 + 三层服务器机箱 + 状态灯（与 tokens.css 同色系） ----
function drawIcon(size) {
  const rgba = Buffer.alloc(size * size * 4)
  const bg = [0x16, 0x1b, 0x22, 0xff] // --bg-surface
  const border = [0x2f, 0x81, 0xf7, 0xff] // --accent
  const unit = [0x1c, 0x22, 0x2b, 0xff] // --bg-elevated
  const ok = [0x3f, 0xb9, 0x50, 0xff] // --ok
  const radius = size * 0.18
  const inRounded = (x, y, x0, y0, x1, y1, r) => {
    if (x < x0 || x >= x1 || y < y0 || y >= y1) return false
    const cx = x < x0 + r ? x0 + r : x >= x1 - r ? x1 - r - 1 : x
    const cy = y < y0 + r ? y0 + r : y >= y1 - r ? y1 - r - 1 : y
    return (x - cx) ** 2 + (y - cy) ** 2 <= r * r
  }
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      let color = null
      if (inRounded(x, y, 0, 0, size, size, radius)) color = bg
      // 外框描边
      const bw = Math.max(2, size * 0.03)
      if (
        inRounded(x, y, 0, 0, size, size, radius) &&
        !inRounded(x, y, bw, bw, size - bw, size - bw, radius - bw)
      ) {
        color = border
      }
      // 三层机箱
      const ux0 = size * 0.2
      const ux1 = size * 0.8
      const uh = size * 0.13
      const gap = size * 0.055
      const uy0 = size * 0.5 - (uh * 3 + gap * 2) / 2
      for (let i = 0; i < 3; i++) {
        const top = uy0 + i * (uh + gap)
        if (inRounded(x, y, ux0, top, ux1, top + uh, size * 0.03)) {
          color = unit
          // 状态灯（左侧圆点）+ 槽线
          const dotCx = ux0 + size * 0.07
          const dotCy = top + uh / 2
          if ((x - dotCx) ** 2 + (y - dotCy) ** 2 <= (size * 0.028) ** 2) color = ok
          if (
            x > ux0 + size * 0.14 &&
            x < ux1 - size * 0.06 &&
            Math.abs(y - dotCy) <= Math.max(1, size * 0.012)
          ) {
            color = border
          }
        }
      }
      if (color) {
        const off = (y * size + x) * 4
        rgba[off] = color[0]
        rgba[off + 1] = color[1]
        rgba[off + 2] = color[2]
        rgba[off + 3] = color[3]
      }
    }
  }
  return rgba
}

// ---- ICO：内嵌 PNG（Vista+ 支持 PNG 压缩的 ICO 条目） ----
function encodeIco(png256) {
  const header = Buffer.alloc(6 + 16)
  header.writeUInt16LE(0, 0) // reserved
  header.writeUInt16LE(1, 2) // type: icon
  header.writeUInt16LE(1, 4) // count
  header[6] = 0 // width 256 -> 0
  header[7] = 0 // height 256 -> 0
  header[8] = 0 // palette
  header[9] = 0 // reserved
  header.writeUInt16LE(1, 10) // planes
  header.writeUInt16LE(32, 12) // bit count
  header.writeUInt32LE(png256.length, 14)
  header.writeUInt32LE(header.length, 18)
  return Buffer.concat([header, png256])
}

mkdirSync(iconDir, { recursive: true })
const targets = [
  ['32x32.png', () => encodePng(32, drawIcon(32))],
  ['128x128.png', () => encodePng(128, drawIcon(128))],
  ['icon.png', () => encodePng(256, drawIcon(256))],
  ['icon.ico', () => encodeIco(encodePng(256, drawIcon(256)))],
]
for (const [name, gen] of targets) {
  const path = join(iconDir, name)
  if (existsSync(path) && !force) {
    console.log(`skip (exists): src-tauri/icons/${name}`)
    continue
  }
  writeFileSync(path, gen())
  console.log(`generated: src-tauri/icons/${name}`)
}
