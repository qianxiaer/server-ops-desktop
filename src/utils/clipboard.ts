import { writeText } from '@tauri-apps/plugin-clipboard-manager'
import { isTauriEnv } from '../api/tauri'

/** 复制文本到系统剪贴板（优先 Tauri 原生插件，降级浏览器 Clipboard API）。 */
export async function copyToClipboard(text: string): Promise<boolean> {
  if (!text) return false
  if (isTauriEnv()) {
    try {
      await writeText(text)
      return true
    } catch {
      // fall through
    }
  }
  try {
    await navigator.clipboard.writeText(text)
    return true
  } catch {
    return false
  }
}
