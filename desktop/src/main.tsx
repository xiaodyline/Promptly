import React from "react";
import ReactDOM from "react-dom/client";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App";
import { SelectionPopup } from "./SelectionPopup";

// 只在主窗口注册编辑会话和快捷键事件，浮窗不能消费工作台的待处理采集。
const popup = isTauri() && getCurrentWindow().label === 'selection';
if (popup) {
  document.documentElement.classList.add('popup-window');
  document.title = 'Promptly 划词浮窗';
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {popup ? <SelectionPopup /> : <App />}
  </React.StrictMode>,
);
