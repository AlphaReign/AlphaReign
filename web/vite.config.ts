import fs from 'node:fs'
import path from 'node:path'
import tailwindcss from '@tailwindcss/vite'
import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'

// The version the page is built for: the server's, from its Cargo.toml. A page of another version
// reloads itself, or asks to, when the server it talks to was updated.
const cargo = fs.readFileSync(path.resolve(import.meta.dirname, '../Cargo.toml'), 'utf8')
const version = /^version\s*=\s*"([^"]+)"/m.exec(cargo)?.[1] ?? 'unknown'

// The dev server proxies API calls to a locally running AlphaReign binary.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  define: { __AR_VERSION__: JSON.stringify(version) },
  resolve: {
    alias: { '@': path.resolve(import.meta.dirname, './src') },
  },
  server: {
    port: 5173,
    proxy: {
      '/api': { target: 'http://127.0.0.1:8282', changeOrigin: false },
    },
  },
})
