export function parseArgs(raw: string): string[] {
  const args: string[] = []
  let value = ''
  let hasArg = false
  let quote: '"' | "'" | null = null
  for (let i = 0; i < raw.length; i++) {
    const char = raw[i]
    const next = raw[i + 1]
    if (!quote && /\s/.test(char)) {
      if (hasArg) args.push(value)
      value = ''
      hasArg = false
      continue
    }
    hasArg = true
    if (quote && char === quote) {
      quote = null
    } else if (!quote && (char === '"' || char === "'")) {
      quote = char
    } else if (char === '\\' && next && (
      (quote === '"' && (next === '"' || next === '\\')) ||
      (!quote && /[\s"'\\]/.test(next))
    )) {
      value += next
      i++
    } else {
      value += char
    }
  }
  if (quote) throw new Error('参数中的引号未闭合。请用成对的引号包住含空格的参数。')
  if (hasArg) args.push(value)
  return args
}

export function formatArgs(args?: string[]): string {
  return (args ?? []).map(arg => {
    if (arg && !/[\s"'\\]/.test(arg)) return arg
    return `"${arg.replace(/\\/g, '\\\\').replace(/"/g, '\\"')}"`
  }).join(' ')
}

const doubleQuoteEscapes: Record<string, string> = { n: '\n', r: '\r', t: '\t', '"': '"', '\\': '\\' }

export function parseEnv(raw: string): Record<string, string> {
  const lines = raw.replace(/^\uFEFF/, '').split(/\r?\n/)
  const entries = new Map<string, string>()
  const seen = new Set<string>()
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i].trimStart()
    if (!line || line.startsWith('#')) continue
    const lineNumber = i + 1
    const match = /^(?:export[ \t]+)?([A-Za-z_][A-Za-z0-9_]*)[ \t]*=[ \t]*/.exec(line)
    if (!match) throw new Error(`环境变量第 ${lineNumber} 行须为 NAME=value。`)
    const [, name] = match
    const key = name.toUpperCase()
    if (seen.has(key)) throw new Error(`环境变量第 ${lineNumber} 行重复定义了 ${name}。`)
    seen.add(key)

    let rest = line.slice(match[0].length)
    const quote = rest[0]
    if (quote !== '"' && quote !== "'" && quote !== '`') {
      entries.set(name, rest.split('#', 1)[0].trimEnd())
      continue
    }

    let value = ''
    let pos = 1
    let closed = false
    while (i < lines.length) {
      while (pos < rest.length) {
        const char = rest[pos++]
        if (char === quote) {
          closed = true
          break
        }
        if (quote === '"' && char === '\\' && pos < rest.length) {
          const escape = rest[pos++]
          value += doubleQuoteEscapes[escape] ?? `\\${escape}`
        } else {
          value += char
        }
      }
      if (closed) break
      if (i + 1 === lines.length) break
      rest = lines[++i]
      pos = 0
      value += '\n'
    }
    if (!closed) throw new Error(`环境变量第 ${lineNumber} 行的引号未闭合。`)
    if (!/^[ \t]*(?:#.*)?$/.test(rest.slice(pos))) {
      throw new Error(`环境变量第 ${i + 1} 行的引号后只能有空格或注释。`)
    }
    entries.set(name, value)
  }
  return Object.fromEntries(entries)
}

export function formatEnv(env?: Record<string, string>): string {
  return Object.entries(env ?? {}).map(([name, value]) => {
    if (!/[^\w./:@%+,=-]/.test(value)) return `${name}=${value}`
    const escaped = value.replace(/\\/g, '\\\\').replace(/"/g, '\\"')
      .replace(/\n/g, '\\n').replace(/\r/g, '\\r').replace(/\t/g, '\\t')
    return `${name}="${escaped}"`
  }).join('\n')
}
