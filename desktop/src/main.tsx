import React from "react";
import ReactDOM from "react-dom/client";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App";
import { SelectionPopup } from "./SelectionPopup";
import { BackgroundNotice } from "./BackgroundNotice";

// 只在主窗口注册编辑会话和快捷键事件，浮窗不能消费工作台的待处理采集。
const label = isTauri() ? getCurrentWindow().label : 'main';
const popup = label === 'selection';
const notice = label === 'selection-status';
if (popup || notice) {
  document.documentElement.classList.add('popup-window');
  document.title = notice ? 'Promptly 提示' : 'Promptly 划词浮窗';
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {notice ? <BackgroundNotice /> : popup ? <SelectionPopup /> : <App />}
  </React.StrictMode>,
);
