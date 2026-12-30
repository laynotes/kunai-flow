import * as monaco from '../node_modules/monaco-editor/esm/vs/editor/editor.api'
import '../node_modules/monaco-editor/esm/vs/base/browser/ui/codicons/codicon/codicon.css'
import '../node_modules/monaco-editor/esm/vs/editor/browser/coreCommands.js'
import '../node_modules/monaco-editor/esm/vs/editor/browser/widget/codeEditor/codeEditorWidget.js'
import '../node_modules/monaco-editor/esm/vs/editor/contrib/bracketMatching/browser/bracketMatching.js'
import '../node_modules/monaco-editor/esm/vs/editor/contrib/clipboard/browser/clipboard.js'
import '../node_modules/monaco-editor/esm/vs/editor/contrib/comment/browser/comment.js'
import '../node_modules/monaco-editor/esm/vs/editor/contrib/contextmenu/browser/contextmenu.js'
import '../node_modules/monaco-editor/esm/vs/editor/contrib/cursorUndo/browser/cursorUndo.js'
import '../node_modules/monaco-editor/esm/vs/editor/contrib/find/browser/findController.js'
import '../node_modules/monaco-editor/esm/vs/editor/contrib/folding/browser/folding.js'
import '../node_modules/monaco-editor/esm/vs/editor/contrib/gotoError/browser/gotoError.js'
import '../node_modules/monaco-editor/esm/vs/editor/contrib/hover/browser/hoverContribution.js'
import '../node_modules/monaco-editor/esm/vs/editor/contrib/indentation/browser/indentation.js'
import '../node_modules/monaco-editor/esm/vs/editor/contrib/lineSelection/browser/lineSelection.js'
import '../node_modules/monaco-editor/esm/vs/editor/contrib/linesOperations/browser/linesOperations.js'
import '../node_modules/monaco-editor/esm/vs/editor/contrib/multicursor/browser/multicursor.js'
import '../node_modules/monaco-editor/esm/vs/editor/contrib/snippet/browser/snippetController2.js'
import '../node_modules/monaco-editor/esm/vs/editor/contrib/suggest/browser/suggestController.js'
import '../node_modules/monaco-editor/esm/vs/editor/contrib/tokenization/browser/tokenization.js'
import '../node_modules/monaco-editor/esm/vs/editor/contrib/wordHighlighter/browser/wordHighlighter.js'
import '../node_modules/monaco-editor/esm/vs/editor/contrib/wordOperations/browser/wordOperations.js'
import '../node_modules/monaco-editor/esm/vs/languages/definitions/yaml/register.js'
import '../node_modules/monaco-editor/esm/vs/languages/definitions/shell/register.js'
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

  monaco.editor.defineTheme('kf-dark-linear', {
    base: 'vs-dark',
    inherit: true,
    rules: [],
    colors: {
      'editor.background': '#111114',
      'editorGutter.background': '#111114',
      'editor.lineHighlightBackground': '#18181c',
    },
  })
  monaco.editor.defineTheme('kf-dark-gitlab', {
    base: 'vs-dark',
    inherit: true,
    rules: [],
    colors: {
      'editor.background': '#0d1117',
      'editorGutter.background': '#0d1117',
      'editor.lineHighlightBackground': '#161b22',
    },
  })
  monaco.editor.defineTheme('kf-dark-yunxiao', {
    base: 'vs-dark',
    inherit: true,
    rules: [],
    colors: {
      'editor.background': '#0d1526',
      'editorGutter.background': '#0d1526',
      'editor.lineHighlightBackground': '#162038',
    },
  })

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

export function resolveMonacoTheme(isDark: boolean, style = 'linear'): string {
  if (!isDark) return 'vs'
  if (style === 'gitlab') return 'kf-dark-gitlab'
  if (style === 'yunxiao') return 'kf-dark-yunxiao'
  return 'kf-dark-linear'
}

export function createYamlEditor(el: HTMLElement, value: string, onChange: (v: string) => void, isDark = false, style = 'linear') {
  setupEnv()
  const ed = monaco.editor.create(el, {
    value, language: 'yaml', theme: resolveMonacoTheme(isDark, style),
    fontSize: 13, lineNumbers: 'on', minimap: { enabled: true },
    automaticLayout: true, scrollBeyondLastLine: false, tabSize: 2, insertSpaces: true,
    wordWrap: 'off', smoothScrolling: true, fontFamily: "'JetBrains Mono', Menlo, monospace",
    padding: { top: 12 }
  })
  ed.onDidChangeModelContent(() => onChange(ed.getValue()))
  return {
    getValue: () => ed.getValue(),
    setValue: (v: string) => { if (ed.getValue() !== v) ed.setValue(v) },
    setTheme: (dark: boolean, nextStyle = 'linear') => { monaco.editor.setTheme(resolveMonacoTheme(dark, nextStyle)) },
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
