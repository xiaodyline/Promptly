// 仅描述前端可见的 IPC 字段，已保存的凭据始终留在 Rust 端。
export const modes = ['concise', 'enhance'] as const;
export type Mode = typeof modes[number];
// 旧模式仅用于还原历史结果，不能提交到模型。
export type ResultMode = Mode | 'polish';
export type Provider = 'OpenAI' | 'DeepSeek';
export type Effort = 'low' | 'medium' | 'high';
export type Profile = { model: string; effort: Effort };
export type Settings = { provider: Provider; profiles: Record<Provider, Profile>; opacity: number; model: string; history_enabled: boolean; shortcut: string; popup_auto_copy: boolean; popup_enabled: boolean };
export type PublicSettings = { keys: Record<Provider, boolean>; catalog: Record<Provider, string[]>; settings: Settings; key_configured: boolean; shortcut_error: string | null; popup_error: string | null };
export type ClipboardMarker = { sequence: number; owner: string; formats: number[]; digest: string };
export type Captured = { text: string; source: string; clipboard_marker: ClipboardMarker | null; ticket: number; editor_baseline: { session: number; revision: number; result_revision: number } | null };
export type OperationStart = { ticket: number; clipboard_marker: ClipboardMarker | null };
export type Result = { optimized_text: string; questions: string[]; history_id: number | null; history_warning: string | null };
export type HistoryItem = { id: number; original: string; result: string; mode: ResultMode; model: string; created_at: string; questions: string[] };
export type HistoryPage = { total: number; matched: number; items: HistoryItem[]; next_before: number | null };
export type Candidate = { result: Result; mode: Mode; original: string };

// 所有错误均以界面提示呈现，不将原文或密钥写入浏览器日志。
export function message(error: unknown): string {
  return typeof error === 'string' ? error : '操作失败，请重试';
}


export type SettingsPage = 'model' | 'popup' | 'shortcut' | 'privacy' | 'about';
export type Section = 'workspace' | 'history' | 'settings';
export type Tone = 'info' | 'success' | 'warning' | 'error';
export type Feedback = { text: string; tone: Tone; copy?: boolean };

/** 工作台与历史共用的模式名称，避免把下次选择误作本次生成模式。 */
export function modeLabel(mode: ResultMode) {
  return ({ concise: '简洁', enhance: '增强', polish: '润色' })[mode];
}
