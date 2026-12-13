#!/usr/bin/env node
/**
 * 生成桌面图标（无第三方依赖，纯 Node 标准库）。
 *
 *   node scripts/make-icon.mjs
 *
 * 产出：
 *   src-tauri/icons/icon.png    1024×1024 彩色应用图标（rust 渐变 + 白色 "cell" 环）
 *   src-tauri/icons/tray.png     32×32   托盘剪影（iconAsTemplate 用，只靠 alpha 成形）
 *
 * 为什么自己画：仓库不希望为了一个图标引入 sharp/canvas 这类原生依赖，
 * 而 PNG 编码只需要 zlib + CRC32，二十行就够。
 */
import { deflateSync } from 'node:zlib';
import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = dirname(fileURLToPath(import.meta.url));
const ICON_DIR = join(HERE, '..', 'src-tauri', 'icons');

/* ---------- PNG 编码 ---------- */

const CRC_TABLE = (() => {
  const table = new Int32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c;
  }
  return table;
})();

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i += 1) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function chunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const body = Buffer.concat([Buffer.from(type, 'ascii'), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body), 0);
  return Buffer.concat([len, body, crc]);
}

function encodePng(width, height, rgba) {
  const stride = width * 4;
  // 每行前缀 filter byte 0（None）
  const raw = Buffer.alloc((stride + 1) * height);
  for (let y = 0; y < height; y += 1) {
    raw[y * (stride + 1)] = 0;
    rgba.copy(raw, y * (stride + 1) + 1, y * stride, (y + 1) * stride);
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // color type: RGBA
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', ihdr),
    chunk('IDAT', deflateSync(raw, { level: 9 })),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

/* ---------- 形状（有向距离场，单位 = 0..1 归一化坐标） ---------- */

const clamp01 = (v) => (v < 0 ? 0 : v > 1 ? 1 : v);

function sdRoundRect(px, py, cx, cy, hw, hh, r) {
  const qx = Math.abs(px - cx) - (hw - r);
  const qy = Math.abs(py - cy) - (hh - r);
  const ox = Math.max(qx, 0);
  const oy = Math.max(qy, 0);
  return Math.hypot(ox, oy) + Math.min(Math.max(qx, qy), 0) - r;
}

function sdCircle(px, py, cx, cy, r) {
  return Math.hypot(px - cx, py - cy) - r;
}

/** 形状覆盖度：0 = 外，1 = 内（1px 归一化宽度做软边，配合超采样） */
const cover = (d) => clamp01(0.5 - d * 512 * 2);

/**
 * 「cell」标记（圆角方环 + 核心圆点）的覆盖度。
 * scale 用来把标记放大/缩小到画布的不同比例。
 */
function markAlpha(u, v, scale) {
  const outer = sdRoundRect(u, v, 0.5, 0.5, 0.212 * scale, 0.212 * scale, 0.068 * scale);
  const inner = sdRoundRect(u, v, 0.5, 0.5, 0.121 * scale, 0.121 * scale, 0.039 * scale);
  const ring = cover(outer) * (1 - cover(inner));
  const core = cover(sdCircle(u, v, 0.5, 0.5, 0.052 * scale));
  return Math.max(ring, core);
}

/**
 * 托盘剪影（32×32，模板图标按 alpha 上色）。
 *
 * 两个坑：
 *   1. **不能带底板** —— 模板图标会把它渲染成一整块实心黑方块；
 *   2. **环要细** —— 菜单栏里按 16pt 显示，粗环会糊成一坨，只留 3~4px 描边。
 */
function trayAlpha(u, v) {
  const outer = sdRoundRect(u, v, 0.5, 0.5, 0.34, 0.34, 0.1);
  const inner = sdRoundRect(u, v, 0.5, 0.5, 0.235, 0.235, 0.07);
  const ring = cover(outer) * (1 - cover(inner));
  const core = cover(sdCircle(u, v, 0.5, 0.5, 0.075));
  return Math.max(ring, core);
}

/**
 * 图标构图：
 *   底板   圆角方块，垂直 rust 渐变 #f97316 → #ea580c
 *   环     白色圆角方环（粗描边），代表 "cell"
 *   核心   环内实心圆点
 */
function sample(u, v, colored) {
  if (!colored) {
    return [0, 0, 0, Math.round(trayAlpha(u, v) * 255)];
  }

  const plate = cover(sdRoundRect(u, v, 0.5, 0.5, 0.46, 0.46, 0.185));
  const mark = markAlpha(u, v, 1);

  const t = clamp01((v - 0.06) / 0.88);
  const top = [249, 115, 22];
  const bottom = [234, 88, 12];
  const bg = [0, 1, 2].map((i) => Math.round(top[i] + (bottom[i] - top[i]) * t));
  // 顶部 12% 叠一层高光，避免大面积纯色显得扁
  const gloss = 1 - clamp01((v - 0.06) / 0.42) * 0.16;

  const base = bg.map((c) => Math.round(c * gloss));
  const rgb = [0, 1, 2].map((i) => Math.round(base[i] + (255 - base[i]) * mark));
  return [rgb[0], rgb[1], rgb[2], Math.round(plate * 255)];
}

function render(size, colored, ss = 4) {
  const out = Buffer.alloc(size * size * 4);
  const inv = 1 / (size * ss);
  for (let y = 0; y < size; y += 1) {
    for (let x = 0; x < size; x += 1) {
      let r = 0;
      let g = 0;
      let b = 0;
      let a = 0;
      for (let sy = 0; sy < ss; sy += 1) {
        for (let sx = 0; sx < ss; sx += 1) {
          const px = sample((x * ss + sx + 0.5) * inv, (y * ss + sy + 0.5) * inv, colored);
          // 预乘 alpha 累加，避免边缘出现黑边
          const pa = px[3] / 255;
          r += px[0] * pa;
          g += px[1] * pa;
          b += px[2] * pa;
          a += pa;
        }
      }
      const n = ss * ss;
      const i = (y * size + x) * 4;
      if (a > 0) {
        out[i] = Math.round(r / a);
        out[i + 1] = Math.round(g / a);
        out[i + 2] = Math.round(b / a);
        out[i + 3] = Math.round((a / n) * 255);
      }
    }
  }
  return encodePng(size, size, out);
}

mkdirSync(ICON_DIR, { recursive: true });
const targets = [
  ['icon.png', 1024, true, 3],
  ['tray.png', 32, false, 4],
];
for (const [name, size, colored, ss] of targets) {
  const file = join(ICON_DIR, name);
  writeFileSync(file, render(size, colored, ss));
  console.log(`wrote ${file} (${size}×${size})`);
}
