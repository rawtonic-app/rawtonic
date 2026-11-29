import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';
import { execFileSync } from 'node:child_process';

// The commit a build is made from, shown in About (where its source is).
if (!process.env.VITE_RAWTONIC_COMMIT) {
  try {
    process.env.VITE_RAWTONIC_COMMIT = execFileSync('git', ['rev-parse', '--short=12', 'HEAD'], {
      encoding: 'utf8',
    }).trim();
  } catch {
    // Not a git checkout: About shows the repository only.
  }
}

const host = process.env.TAURI_DEV_HOST;

// Tests run in the test environment whatever NODE_ENV the shell exports:
// react and react-dom pick their production build (without act) from it, so
// NODE_ENV=production fails every render test.
if (process.env.VITEST) process.env.NODE_ENV = 'test';

// https://vitejs.dev/config/
export default defineConfig(async () => ({
  plugins: [tailwindcss(), react()],

  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: 'ws',
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      ignored: ['**/src-tauri/**'],
    },
  },

  envPrefix: ['VITE_', 'TAURI_ENV_*'],
  // Profiling builds: react-dom's profiling build, so <Profiler> reports
  // commit durations (PerfProfiler in usePerformanceDiagnostics.ts).
  resolve: process.env.VITE_RAWTONIC_PERF === '1'
    ? { alias: [{ find: /^react-dom\/client$/, replacement: 'react-dom/profiling' }] }
    : undefined,
  // Profiling builds keep component names for the render census
  // (utils/renderCensus.ts).
  esbuild: process.env.VITE_RAWTONIC_PERF === '1' ? { keepNames: true } : undefined,
  build: {
    minify: !process.env.TAURI_ENV_DEBUG ? 'esbuild' : false,
    sourcemap: !!process.env.TAURI_ENV_DEBUG,
  },

  // Vitest (`npm test`).
  test: {
    globals: false,
    // Component tests (.tsx) run in jsdom; plain .ts tests run in node, where a test needs no
    // window and the jsdom environment is not created for each of them (vitest reported 380 creations
    // taking 510 s over the workers, 41 % of tracked time, at host load 15–25: FTT1 2026-11-29). A .ts test that needs the DOM says so: `// @vitest-environment jsdom` on its first line.
    projects: [
      { extends: true, test: { name: 'logic', environment: 'node', include: ['src/**/*.test.ts'] } },
      { extends: true, test: { name: 'dom', environment: 'jsdom', include: ['src/**/*.test.tsx'] } }
    ],
    // A shell NODE_ENV beats test.env (the line above covers that); this also
    // covers vitest loading the config in another process.
    env: { NODE_ENV: 'test' },
  },
}));
