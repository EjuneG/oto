import { defineConfig } from 'vite';
import vue from '@vitejs/plugin-vue';
import { createSvgIconsPlugin } from 'vite-plugin-svg-icons';
import path from 'path';

export default defineConfig({
  plugins: [
    vue(),
    createSvgIconsPlugin({
      iconDirs: [path.resolve(process.cwd(), 'src/assets/icons')],
      symbolId: 'icon-[name]',
    }),
  ],
  resolve: {
    alias: {
      '@': path.resolve(__dirname, 'src'),
    },
  },
  css: {
    preprocessorOptions: {
      scss: {
        silenceDeprecations: ['legacy-js-api'],
      },
    },
  },
  build: {
    cssMinify: false,
    rollupOptions: {
      input: {
        main: path.resolve(__dirname, 'index.html'),
        mini: path.resolve(__dirname, 'mini.html'),
      },
    },
  },
  server: {
    port: Number(process.env.DEV_SERVER_PORT) || 20201,
    strictPort: true,
  },
  define: {
    'process.platform': JSON.stringify('linux'),
    'process.env': JSON.stringify({
      IS_ELECTRON: true,
      IS_TAURI: true,
      VUE_APP_NETEASE_API_URL: '/api',
      VUE_APP_ELECTRON_API_URL: '/api',
    }),
  },
});
