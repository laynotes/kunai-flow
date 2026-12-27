import * as monaco from 'monaco-editor'
import '../node_modules/monaco-editor/min/vs/editor/editor.main.css'
import editorWorker from '../node_modules/monaco-editor/esm/vs/editor/editor.worker?worker'

let initialized = false

function setupEnv() {
  if (initialized) return
  initialized = true
  ;(self as any).MonacoEnvironment = { getWorker: () => new editorWorker() }

  const snippets: Record<string, { body: string; detail: string }> = {
    jobs: { body: 'jobs:\n  ${1:workflow}:\n    runs-on: local\n    steps:\n      - name: ${2:构建}\n        run: ${3:bash build.sh}\n', detail: 'GitHub 风格工作流入口' },
    run: { body: 'run: ${1:echo hello}\n', detail: '执行 Shell 命令' },
    'uses-health': { body: 'uses: health-check\nwith:\n  url: ${1:http://127.0.0.1:8080/health}\n', detail: 'HTTP 健康检查步骤' },
    'uses-approval': { body: 'uses: approval\ntimeout: 86400\n', detail: '人工审批暂停节点' },
    'uses-api': { body: 'uses: api-test\nwith:\n  base_url: ${1:http://127.0.0.1:8080}\n', detail: '执行 API 测试用例' },
    'uses-ai': { body: 'uses: ai-test\nwith:\n  openapi: openapi.json\n  base_url: ${1:http://127.0.0.1:8080}\n', detail: 'KunAIProxy 生成并执行 API 用例' },
    'if-cond': { body: "if: params.${1:ENV} == '${2:test}'\n", detail: '执行条件分支（支持 params.X / branch / && / ||）' },
    parallel: { body: 'id: ${1:task-a}\nname: ${2:并行任务}\nrun: ${3:echo A}\nnext:\n  - ${4:next_node_id}\n', detail: '带节点 ID 与显式出边的分叉节点' }
  }

  monaco.languages.registerCompletionItemProvider('yaml', {
    provideCompletionItems(model, position) {
      const word = model.getWordUntilPosition(position)
      const range = new monaco.Range(position.lineNumber, word.startColumn, position.lineNumber, word.endColumn)
      const suggestions: monaco.languages.CompletionItem[] = Object.entries(snippets).map(([k, s]) => ({
        label: k, kind: monaco.languages.CompletionItemKind.Snippet,
        detail: s.detail, documentation: s.body,
        insertText: s.body, insertTextRules: monaco.languages.CompletionItemInsertTextRule.InsertAsSnippet,
        range
      }))
      for (const kw of ['name:', 'steps:', 'with:', 'timeout:', 'retries:', 'continueOnError:', 'group:', 'next:']) {
        suggestions.push({ label: kw, kind: monaco.languages.CompletionItemKind.Field, insertText: kw + ' ', range })
      }
      return { suggestions }
    }
  })
}


function lineOfError(model: monaco.editor.ITextModel, msg: string): number {
  const key = msg.match(/「([^」]+)」/)?.[1] || msg.match(/第 (\d+)/)?.[1]
  if (key) {
    const found = model.findMatches(key.replace(/^(\d+)$/, 'name: $1'), true, false, false, null, true)
    if (found.length) return found[0].range.startLineNumber
  }
  return 1
}

export function createYamlEditor(el: HTMLElement, value: string, onChange: (v: string) => void) {
  setupEnv()
  const ed = monaco.editor.create(el, {
    value, language: 'yaml', theme: 'vs-dark',
    fontSize: 13, lineNumbers: 'on', minimap: { enabled: true },
    automaticLayout: true, scrollBeyondLastLine: false, tabSize: 2, insertSpaces: true,
    wordWrap: 'off', smoothScrolling: true, fontFamily: "'JetBrains Mono', Menlo, monospace",
    padding: { top: 12 }
  })
  ed.onDidChangeModelContent(() => onChange(ed.getValue()))
  return {
    getValue: () => ed.getValue(),
    setValue: (v: string) => { if (ed.getValue() !== v) ed.setValue(v) },
    gotoError: (msg: string) => {
      const model = ed.getModel(); if (!model) return
      const line = lineOfError(model, msg)
      ed.revealLineInCenter(line); ed.setPosition({ lineNumber: line, column: 1 }); ed.focus()
    },
    setErrors: (errors: string[]) => {
      const model = ed.getModel()
      if (!model) return
      const markers = errors.map(msg => {
        const line = lineOfError(model, msg)
        return { severity: monaco.MarkerSeverity.Error, message: msg, startLineNumber: line, endLineNumber: line, startColumn: 1, endColumn: model.getLineMaxColumn(line) }
      })
      monaco.editor.setModelMarkers(model, 'workflow-validator', markers)
    },
    dispose: () => ed.dispose(),
    layout: () => ed.layout(),
    insert: (text: string) => { const sel = ed.getSelection(); if (sel) ed.executeEdits('snippet', [{ range: sel, text, forceMoveMarkers: true }]); ed.focus(); }
  }
}
export type YamlEditorHandle = ReturnType<typeof createYamlEditor>
