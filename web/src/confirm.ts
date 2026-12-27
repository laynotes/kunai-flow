// Naive UI 的 dialog.warning() 返回 DialogReactive（不是 Promise），直接 await 不会等用户点确认。
export function confirmDialog(dialog: any, opts: { title: string; content: string; positiveText?: string; negativeText?: string }): Promise<boolean> {
  return new Promise(resolve => {
    dialog.warning({
      ...opts,
      onPositiveClick: () => resolve(true),
      onNegativeClick: () => resolve(false),
      onClose: () => resolve(false)
    })
  })
}
