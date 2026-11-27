import { defineConfig } from 'vite';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const directory = dirname(fileURLToPath(import.meta.url));
export default defineConfig({
  define: { 'process.env.NODE_ENV': JSON.stringify('production') },
  build: {
    target: 'es2020',
    minify: 'esbuild',
    outDir: resolve(directory, '../watch-dist'),
    emptyOutDir: true,
    lib: { entry: resolve(directory, 'src/index.tsx'), formats: ['iife'], name: 'HyzWatch', fileName: () => 'watch-app.js' },
  },
});
