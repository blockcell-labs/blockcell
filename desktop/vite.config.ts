import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

// 桌面端是独立前端：产物 dist/ 由 Tauri 直接加载（file:// 或 tauri://），
// 因此 base 用相对路径。网关地址不在构建期写死，运行时从 window.__BLOCKCELL__ 读取。
export default defineConfig({
  base: './',
  plugins: [react()],
  server: { port: 5175, strictPort: true },
  build: { outDir: 'dist', emptyOutDir: true, target: 'es2022' },
});
