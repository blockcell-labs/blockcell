#!/usr/bin/env node
import { deflateSync } from 'node:zlib';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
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

const source = readFileSync(join(HERE, '..', 'public', 'favicon.svg'), 'utf8');
const shapes = [...source.matchAll(/<rect\s+([^>]+)\/>/g)].map(([, attributes]) => {
  const fields = Object.fromEntries([...attributes.matchAll(/(\w+)="([^"]+)"/g)].map(([, key, value]) => [key, value]));
  const { x = '0', y = '0', width, height, rx = '0', fill } = fields;
  if (!/^#[a-f\d]{6}$/i.test(fill) || ![x, y, width, height, rx].every(value => Number.isFinite(Number(value)))) {
    throw new Error('Unsupported favicon rectangle');
  }
  return {
    centerX: Number(x) + width / 2, centerY: Number(y) + height / 2,
    halfWidth: width / 2, halfHeight: height / 2, radius: Number(rx),
    color: [...Buffer.from(fill.slice(1), 'hex'), 255],
  };
}).reverse();
if (!source.includes('viewBox="0 0 32 32"') || !shapes.length || /<(?!svg\b|rect\b|\/svg>)/.test(source)) {
  throw new Error('Expected a 32×32 SVG composed of rounded rectangles');
}

const transparent = [0, 0, 0, 0];
function sample(column, row) {
  for (const shape of shapes) {
    const offsetX = Math.abs(column - shape.centerX) - shape.halfWidth;
    const offsetY = Math.abs(row - shape.centerY) - shape.halfHeight;
    if (offsetX > 0 || offsetY > 0) continue;
    const cornerX = Math.max(0, offsetX + shape.radius);
    const cornerY = Math.max(0, offsetY + shape.radius);
    if (cornerX ** 2 + cornerY ** 2 <= shape.radius ** 2) return shape.color;
  }
  return transparent;
}

function render(size, inset, ss) {
  const out = Buffer.alloc(size * size * 4);
  const inv = 32 / ((size - 2 * inset) * ss);
  for (let y = inset; y < size - inset; y += 1) {
    for (let x = inset; x < size - inset; x += 1) {
      let r = 0;
      let g = 0;
      let b = 0;
      let a = 0;
      for (let sy = 0; sy < ss; sy += 1) {
        for (let sx = 0; sx < ss; sx += 1) {
          const px = sample(((x - inset) * ss + sx + 0.5) * inv, ((y - inset) * ss + sy + 0.5) * inv);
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
  { name: 'icon.png', size: 1024, inset: 100, ss: 3 },
  { name: 'tray.png', size: 32, inset: 3, ss: 8 },
];
for (const { name, size, inset, ss } of targets) {
  const file = join(ICON_DIR, name);
  writeFileSync(file, render(size, inset, ss));
  console.log(`wrote ${file} (${size}×${size})`);
}
