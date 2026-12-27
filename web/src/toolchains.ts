export interface PluginSpec {
  key: string
  name: string
  options: string[]
  defaultValue: string
  envHint: string
  probeKey: string
  allowCustom?: boolean
}

export interface StackSpec {
  key: string
  label: string
  tag: string
  desc: string
  plugins: PluginSpec[]
  pipelineName: string
  buildCmd: string
  artifacts: string
}

export const stackPresets: Record<string, StackSpec> = {
  java: {
    key: 'java', label: 'Java', tag: 'JVM', desc: '适用 Spring Boot、普通 Maven 多模块工程。版本切换通过 JAVA_HOME 与 PATH 注入实现。',
    plugins: [
      { key: 'jdk', name: 'JDK 运行环境', options: ['8', '11', '17', '21'], defaultValue: '17', probeKey: 'java', envHint: '探测 java -version（仅 LTS 大版本：8 / 11 / 17 / 21）；本机优先从 sdkman 目录补齐 JAVA_HOME' },
      { key: 'maven', name: 'Maven 构建工具', options: ['3.9', '3.8'], defaultValue: '3.9', probeKey: 'maven', envHint: '探测 mvn -version；3.9 配置兼容目标机已装的 3.8（过渡兼容）' }
    ],
    pipelineName: 'Java Maven 构建', buildCmd: 'mvn -B package', artifacts: 'target/*.jar'
  },
  web: {
    key: 'web', label: 'Web', tag: 'Node', desc: '适用 Vue、React、Node.js 服务。包管理器（npm / pnpm / yarn）使用目标机已安装版本。',
    plugins: [
      { key: 'node', name: 'Node.js 运行时', options: ['22', '24'], defaultValue: '22', probeKey: 'node', envHint: '探测 node -v（22 / 24 LTS 大版本）；npm / pnpm 脚本直接在 shell 步骤里执行' }
    ],
    pipelineName: 'Web 前端构建', buildCmd: 'npm ci && npm run build', artifacts: 'dist/*'
  },
  rust: {
    key: 'rust', label: 'Rust', tag: 'Cargo', desc: '适用 Cargo 工程与单二进制交付。支持 stable 或精确到主/次版本前缀。',
    plugins: [
      { key: 'rust', name: 'Rust 工具链（rustc / cargo）', options: ['stable', '1.98', '1.95', '1.90'], defaultValue: 'stable', probeKey: 'rust', allowCustom: true, envHint: '选 stable 只校验已安装 rustc/cargo；选具体版本（如 1.98）按版本前缀匹配（1.98.x 均通过），可用 rustup 管理' }
    ],
    pipelineName: 'Rust 二进制构建', buildCmd: 'cargo build --release', artifacts: 'target/release/*'
  },
  go: {
    key: 'go', label: 'Go', tag: 'Go', desc: '适用 Go 微服务与 CLI 工具，跨平台编译命令在 shell 步骤里自由指定。',
    plugins: [
      { key: 'go', name: 'Go 工具链', options: ['1.25', '1.24', '1.23', '1.22'], defaultValue: '1.24', probeKey: 'go', allowCustom: true, envHint: '探测 go version，按版本前缀匹配（如 1.24 匹配 go1.24.x）；支持手动输入其他版本号' }
    ],
    pipelineName: 'Go 服务构建', buildCmd: 'go build -o bin/app ./...', artifacts: 'bin/app'
  }
}
