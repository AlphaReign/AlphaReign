import fs from 'node:fs'
import path from 'node:path'
import tailwindcss from '@tailwindcss/vite'
import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'

// The version the page is built for: the server's, from its Cargo.toml. A page of another version
// reloads itself, or asks to, when the server it talks to was updated.
// AR_VERSION wins; without either the page does not compare versions ("unknown").
const cargoFile = path.resolve(import.meta.dirname, '../Cargo.toml')
const cargo = fs.existsSync(cargoFile) ? fs.readFileSync(cargoFile, 'utf8') : ''
const version = process.env.AR_VERSION || (/^version\s*=\s*"([^"]+)"/m.exec(cargo)?.[1] ?? 'unknown')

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
