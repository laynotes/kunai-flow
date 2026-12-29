// Naive UI 的 dialog.warning()/error()/info() 返回 DialogReactive（不是 Promise），直接 await 不会等用户点确认。
const DESTRUCTIVE_RE = /删除|移除|吊销|清空|解绑/

export function confirmDialog(
  dialog: any,
  opts: { title: string; content: string; positiveText?: string; negativeText?: string; type?: 'warning' | 'error' | 'info' }
): Promise<boolean> {
  const { type, ...rest } = opts
  const kind = type ?? (DESTRUCTIVE_RE.test(opts.positiveText || '') || DESTRUCTIVE_RE.test(opts.title) ? 'error' : 'warning')
  return new Promise(resolve => {
    dialog[kind]({
      ...rest,
      onPositiveClick: () => resolve(true),
      onNegativeClick: () => resolve(false),
      onClose: () => resolve(false)
    })
  })
}
