import { ElMessage } from 'element-plus/es/components/message/index'
import { t } from '@/i18n'

export async function copyTextWithFeedback(text: string): Promise<boolean> {
  try {
    await window.LiteConnect.clipboardWriteText(text)
    return true
  } catch {
    ElMessage.error(t('common.copyFailed'))
    return false
  }
}
