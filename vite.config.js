import { defineConfig } from 'vite';

export default defineConfig({
  publicDir: false,
  build: {
    outDir: 'public/build',
    rollupOptions: {
      input: { styles: 'resources/css/app.css', app: 'resources/js/app.js' },
      output: { assetFileNames: 'app.[ext]', entryFileNames: '[name].js' },
    },
  },
});
