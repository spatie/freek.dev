import { defineConfig } from 'vite';

export default defineConfig({
  publicDir: false,
  build: {
    outDir: 'public/build',
    rollupOptions: {
      input: 'resources/css/app.css',
      output: { assetFileNames: 'app.[ext]' },
    },
  },
});
