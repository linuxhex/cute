#!/usr/bin/env node
// 品牌幽灵转色头像生成（对齐 panel scripts/gen-avatars.mjs v2 的口径）：
// 源图 = panel 的应用图标本体 buildResources/icon.png（橙色幽灵，与 panel Dock 同一张图）。
// 用户拍板：cute 名单头像就是 panel 幽灵换工服（panel gen-avatars.mjs:23 SOURCE 同款）。
// 只转「高饱和像素」的色相（sat > 0.12 闸），保留每像素饱和度与明度——
// 黑底/白边是低饱和像素不参与染色，每张都是"同一只幽灵穿不同工服"。
// 幂等：无随机、无时间戳；纯 stdlib（zlib + 手写 PNG chunk），不引任何依赖。
import { readFileSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { inflateSync, deflateSync } from 'node:zlib'

const ROOT = '/Users/caomunian/Study/cute'
const PANEL_ROOT = '/Users/caomunian/Study/panel'
const SOURCE = path.join(PANEL_ROOT, 'buildResources/icon.png')
const OUT_DIR = path.join(ROOT, 'app/assets/bundled/png')
const OUT_PX = 128

// 8 档色相偏移（相对源图主色相），与 panel HUES 完全一致（gen-avatars.mjs:31）
const HUES = [
  { name: 'amber', delta: 0 },
  { name: 'coral', delta: -18 },
  { name: 'rose', delta: 300 },
  { name: 'violet', delta: 245 },
  { name: 'azure', delta: 165 },
  { name: 'teal', delta: 130 },
  { name: 'lime', delta: 75 },
  { name: 'sand', delta: 42 },
]

function crc32(buf) {
  let c = ~0
  for (let i = 0; i < buf.length; i++) {
    c ^= buf[i]
    for (let k = 0; k < 8; k++) c = c & 1 ? (c >>> 1) ^ 0xedb88320 : c >>> 1
  }
  return ~c >>> 0
}

function chunk(type, data) {
  const len = Buffer.alloc(4)
  len.writeUInt32BE(data.length)
  const body = Buffer.concat([Buffer.from(type, 'latin1'), data])
  const crc = Buffer.alloc(4)
  crc.writeUInt32BE(crc32(body))
  return Buffer.concat([len, body, crc])
}

function readPng(file) {
  const raw = readFileSync(file)
  if (raw.readUInt32BE(0) !== 0x89504e47) throw new Error('不是 PNG：' + file)
  const ihdr = raw.subarray(16, 29)
  const width = ihdr.readUInt32BE(0)
  const height = ihdr.readUInt32BE(4)
  const depth = ihdr[8]
  const colorType = ihdr[9]
  const interlace = ihdr[12]
  if ((depth !== 16 && depth !== 8) || colorType !== 6 || interlace !== 0) {
    throw new Error(`本脚本只支持非隔行 8/16-bit RGBA，实际 depth=${depth} colorType=${colorType} interlace=${interlace}`)
  }
  const idat = []
  for (let off = 8; off + 8 <= raw.length; ) {
    const len = raw.readUInt32BE(off)
    const type = raw.toString('latin1', off + 4, off + 8)
    if (type === 'IDAT') idat.push(raw.subarray(off + 8, off + 8 + len))
    off += 12 + len
  }
  const bpp = depth / 2 // RGBA × (8bit=1字节/通道 | 16bit=2字节/通道)
  const stride = width * bpp
  const data = inflateSync(Buffer.concat(idat))
  if (data.length !== height * (stride + 1)) throw new Error('IDAT 长度对不上')
  const out = Buffer.alloc(height * stride)
  let prev = Buffer.alloc(stride)
  for (let y = 0; y < height; y++) {
    const base = y * (stride + 1)
    const filter = data[base]
    const line = data.subarray(base + 1, base + 1 + stride)
    const cur = Buffer.alloc(stride)
    for (let x = 0; x < stride; x++) {
      const a = x >= bpp ? cur[x - bpp] : 0
      const b = prev[x]
      const c = x >= bpp ? prev[x - bpp] : 0
      const v = line[x]
      let value
      switch (filter) {
        case 0: value = v; break
        case 1: value = v + a; break
        case 2: value = v + b; break
        case 3: value = v + ((a + b) >> 1); break
        case 4: {
          const p = a + b - c
          const pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c)
          value = v + (pa <= pb && pa <= pc ? a : pb <= pc ? b : c)
          break
        }
        default: throw new Error(`未知 filter=${filter}`)
      }
      cur[x] = value & 0xff
    }
    cur.copy(out, y * stride)
    prev = cur
  }
  return { width, height, pixels: out }
}

function rgbToHsl(r, g, b) {
  const max = Math.max(r, g, b), min = Math.min(r, g, b)
  const l = (max + min) / 510
  if (max === min) return [0, 0, l]
  const d = max - min
  const s = l > 0.5 ? d / (510 - max - min) : d / (max + min)
  let h
  if (max === r) h = ((g - b) / d + (g < b ? 6 : 0)) / 6
  else if (max === g) h = ((b - r) / d + 2) / 6
  else h = ((r - g) / d + 4) / 6
  return [h, s, l]
}

function hslToRgb(h, s, l) {
  if (s === 0) { const v = Math.round(l * 255); return [v, v, v] }
  const q = l < 0.5 ? l * (1 + s) : l + s - l * s
  const p = 2 * l - q
  const f = (t) => {
    if (t < 0) t += 1
    if (t > 1) t -= 1
    if (t < 1 / 6) return p + (q - p) * 6 * t
    if (t < 1 / 2) return q
    if (t < 2 / 3) return p + (q - p) * (2 / 3 - t) * 6
    return p
  }
  return [Math.round(f(h + 1 / 3) * 255), Math.round(f(h) * 255), Math.round(f(h - 1 / 3) * 255)]
}

/** 任意位深 RGBA → 8-bit RGBA + 色相偏移（降采样用 box-average 防缩图锯齿）；
 *  panel 幽灵源图本身不透明、无近白背景，洪泛抠底判据（nearWhite/nearSeed）自然不命中，
 *  保留这段只为口径与 panel 一致。 */
function recolor({ width, height, pixels, bytesPerChannel }, deltaDeg) {
  const outW = OUT_PX, outH = OUT_PX
  const bpp = bytesPerChannel * 4
  // 先把源图降采样到目标尺寸（带 alpha 合成），再做洪泛
  const dw = OUT_PX, dh = OUT_PX
  const down = Buffer.alloc(dw * dh * 4)
  const sx = width / dw, sy = height / dh
  for (let oy = 0; oy < dh; oy++) {
    const y0 = Math.floor(oy * sy), y1 = Math.max(y0 + 1, Math.floor((oy + 1) * sy))
    for (let ox = 0; ox < dw; ox++) {
      const x0 = Math.floor(ox * sx), x1 = Math.max(x0 + 1, Math.floor((ox + 1) * sx))
      let r = 0, g = 0, b = 0, a = 0, n = 0
      for (let yy = y0; yy < y1; yy++) {
        for (let xx = x0; xx < x1; xx++) {
          const i = (yy * width + xx) * bpp
          // 16-bit 通道是大端（PNG 规范）：取高字节；8-bit 直通
          if (bytesPerChannel === 2) {
            r += pixels[i]; g += pixels[i + 2]; b += pixels[i + 4]; a += pixels[i + 6]
          } else {
            r += pixels[i]; g += pixels[i + 1]; b += pixels[i + 2]; a += pixels[i + 3]
          }
          n++
        }
      }
      const o = (oy * dw + ox) * 4
      down[o] = Math.round(r / n); down[o + 1] = Math.round(g / n)
      down[o + 2] = Math.round(b / n); down[o + 3] = Math.round(a / n)
    }
  }
  // 洪泛：种子=四角，判据=「近白」或「与边框主色接近」。只抠掉与边框连通的背景，图标内白色笔画保留。
  const seedIdx = (1 * dw + 1) * 4
  const sr = down[seedIdx], sg = down[seedIdx + 1], sb = down[seedIdx + 2]
  const isBgColor = (i) => {
    const o = i * 4
    const nearWhite = Math.min(down[o], down[o + 1], down[o + 2]) > 80
    const nearSeed =
      Math.abs(down[o] - sr) + Math.abs(down[o + 1] - sg) + Math.abs(down[o + 2] - sb) <= 30
    return nearWhite || nearSeed
  }
  const seen = new Uint8Array(dw * dh)
  const queue = []
  for (let x = 0; x < dw; x++) {
    for (const y of [0, dh - 1]) {
      const i = y * dw + x
      if (isBgColor(i)) queue.push(i)
    }
  }
  for (let y = 0; y < dh; y++) {
    for (const x of [0, dw - 1]) {
      const i = y * dw + x
      if (isBgColor(i)) queue.push(i)
    }
  }
  while (queue.length) {
    const i = queue.pop()
    seen[i] = 1
    const x = i % dw, y = (i - x) / dw
    for (const [nx, ny] of [[x - 1, y], [x + 1, y], [x, y - 1], [x, y + 1]]) {
      if (nx < 0 || ny < 0 || nx >= dw || ny >= dh) continue
      const j = ny * dw + nx
      if (!seen[j] && isBgColor(j)) queue.push(j)
    }
  }
  const out = Buffer.alloc(dw * dh * 4)
  for (let i = 0; i < dw * dh; i++) {
    const o = i * 4
    let r = down[o], g = down[o + 1], b = down[o + 2], a = down[o + 3]
    if (seen[i]) { r = 0; g = 0; b = 0; a = 0 }
    else if (deltaDeg !== 0) {
      const max = Math.max(r, g, b), min = Math.min(r, g, b)
      const sat = max === 0 ? 0 : (max - min) / max
      if (sat > 0.12) {
        const [h, s, l] = rgbToHsl(r, g, b)
        ;[r, g, b] = hslToRgb((h + deltaDeg / 360 + 1) % 1, s, l)
      }
    }
    out[o] = r; out[o + 1] = g; out[o + 2] = b; out[o + 3] = a
  }
  return { width: dw, height: dh, pixels: out }
}

// readPng 返回里补上位深信息
const srcMeta = { bytesPerChannel: readFileSync(SOURCE).readUInt8(24) / 8 }

function writePng(file, { width, height, pixels }) {
  const stride = width * 4
  const raw = Buffer.alloc(height * (stride + 1))
  for (let y = 0; y < height; y++) {
    raw[y * (stride + 1)] = 0 // filter: None
    pixels.copy(raw, y * (stride + 1) + 1, y * stride, (y + 1) * stride)
  }
  const ihdr = Buffer.alloc(13)
  ihdr.writeUInt32BE(width, 0)
  ihdr.writeUInt32BE(height, 4)
  ihdr[8] = 8; ihdr[9] = 6; ihdr[10] = 0; ihdr[11] = 0; ihdr[12] = 0
  writeFileSync(file, Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', ihdr),
    chunk('IDAT', deflateSync(raw, { level: 9 })),
    chunk('IEND', Buffer.alloc(0)),
  ]))
}

// 品牌 agent 的头像 = 对应幽灵档的副本（panel gen-avatars.mjs:228 同款）：claude→coral、qoder→azure
const src = Object.assign(readPng(SOURCE), { bytesPerChannel: readFileSync(SOURCE).readUInt8(24) / 8 })
console.log(`源图 ${src.width}x${src.height} ${src.bytesPerChannel * 8}-bit RGBA`)
for (const hue of HUES) {
  const file = path.join(OUT_DIR, `seal-${hue.name}.png`)
  writePng(file, recolor(src, hue.delta))
  console.log(`✓ seal-${hue.name}.png (delta ${hue.delta}°)`)
}

// panel gen-avatars.mjs:228 同款：品牌 agent 头像 = 对应幽灵档的副本
for (const { agent, hue } of [
  { agent: 'claude', hue: 'coral' },
  { agent: 'qoder', hue: 'azure' },
]) {
  writeFileSync(path.join(OUT_DIR, `seal-${agent}.png`), readFileSync(path.join(OUT_DIR, `seal-${hue}.png`)))
  console.log(`✓ seal-${agent}.png → seal-${hue}.png`)
}
