import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
// @ts-expect-error 当前模板未引入 Node 类型定义
import process from "node:process";
const host = process.env.TAURI_DEV_HOST;

export default defineConfig(() => ({
  plugins: [react()],

  // 保留 Rust 编译错误，避免开发服务器清屏。
  clearScreen: false,
  // Tauri 依赖固定端口，冲突时直接报错。
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // Rust 编译产物不应触发前端重复刷新。
      ignored: ["**/src-tauri/**"],
    },
  },
}));
