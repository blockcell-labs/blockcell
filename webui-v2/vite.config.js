import { defineConfig } from 'vite'

const proxy = { '/v1': { target: process.env.BLOCKCELL_GATEWAY || 'http://127.0.0.1:18790', ws: true } }

export default defineConfig({
  base: './',
  resolve: { dedupe: ['react','react-dom'] },
  server: { host: '127.0.0.1', port: 3218, proxy },
  preview: { host: '127.0.0.1', port: 4218, proxy },
})
