import { execFileSync } from 'node:child_process'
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

// The commit the page is built from, written into index.html as <meta name="alphareign-build">. The
// server reads it at start and says whether the page it carries was built from its own commit.
// AR_COMMIT wins (the Docker build has no .git folder); else git; else "unknown".
function gitCommit(): string {
  try {
    return execFileSync('git', ['rev-parse', 'HEAD'], { cwd: import.meta.dirname, stdio: ['ignore', 'pipe', 'ignore'] })
      .toString()
      .trim()
  } catch {
    return ''
  }
}
const commit = (process.env.AR_COMMIT?.trim() || gitCommit() || 'unknown').slice(0, 7)

// The dev server proxies API calls to a locally running AlphaReign binary.
export default defineConfig({
  plugins: [
    react(),
    tailwindcss(),
    {
      name: 'alphareign-build',
      transformIndexHtml: () => [{ tag: 'meta', attrs: { name: 'alphareign-build', content: `${version} ${commit}` }, injectTo: 'head' }],
    },
  ],
  define: { __AR_VERSION__: JSON.stringify(version) },
  resolve: {
    alias: { '@': path.resolve(import.meta.dirname, './src') },
  },
  server: {
    port: 5173,
    proxy: {
      '/api': { target: 'http://127.0.0.1:8282', changeOrigin: false },
      '/stream': { target: 'http://127.0.0.1:8282', changeOrigin: false },
    },
  },
})
