import { defineConfig } from 'vite';

export default defineConfig({
  publicDir: false,
  build: {
    outDir: 'public/build',
    manifest: true,
    rollupOptions: {
      input: { styles: 'resources/css/app.css', app: 'resources/js/app.js' },
    },
  },
});
