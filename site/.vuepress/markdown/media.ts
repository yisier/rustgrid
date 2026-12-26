/**
 * Markdown presentation tweaks for the documentation pages:
 * - tables are wrapped in a horizontal scroll container;
 * - a paragraph that contains only one image becomes a `<figure>` with its alt text as caption.
 *
 * Both are emitted as plain HTML blocks so the statically rendered markup and the client-side
 * render match without any DOM rewriting (which also keeps the medium-zoom plugin happy).
 */

interface MarkdownToken {
  type: string
  tag: string
  content: string
  children: MarkdownToken[] | null
  block: boolean
  attrGet: (name: string) => string | null
}

import { existsSync, readFileSync } from 'node:fs'
import { dirname, resolve } from 'node:path'

interface MarkdownEnv {
  filePath?: string
  filePathRelative?: string | null
}

interface MarkdownState {
  tokens: MarkdownToken[]
  env?: MarkdownEnv
  Token: new (type: string, tag: string, nesting: number) => MarkdownToken
}

type RenderRule = (
  tokens: MarkdownToken[],
  idx: number,
  options: unknown,
  env: unknown,
  self: { renderToken: (tokens: MarkdownToken[], idx: number, options: unknown) => string },
) => string

interface MarkdownRenderer {
  renderer: {
    rules: Record<string, RenderRule | undefined>
  }
  core: {
    ruler: {
      after: (afterName: string, ruleName: string, fn: (state: MarkdownState) => void) => void
    }
  }
}

function escapeHtml(value: string): string {
  return value
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
}

/** Read the pixel size from a PNG header so screenshots reserve their aspect ratio. */
function pngSize(filePath: string | undefined, src: string): { width: number; height: number } | null {
  if (!filePath || !src.toLowerCase().endsWith('.png')) return null
  try {
    const absolute = resolve(dirname(filePath), src)
    if (!existsSync(absolute)) return null
    const buffer = readFileSync(absolute)
    if (buffer.length < 24) return null
    if (buffer.readUInt32BE(0) !== 0x89504e47 || buffer.readUInt32BE(4) !== 0x0d0a1a0a) return null
    const width = buffer.readUInt32BE(16)
    const height = buffer.readUInt32BE(20)
    return width > 0 && height > 0 ? { width, height } : null
  } catch {
    return null
  }
}

export function mediaPlugin(md: MarkdownRenderer): void {
  const rules = md.renderer.rules
  const defaultTableOpen =
    rules.table_open ??
    ((tokens, idx, options, _env, self) => self.renderToken(tokens, idx, options))
  const defaultTableClose =
    rules.table_close ??
    ((tokens, idx, options, _env, self) => self.renderToken(tokens, idx, options))

  rules.table_open = (tokens, idx, options, env, self) =>
    `<div class="rg-table-wrap">${defaultTableOpen(tokens, idx, options, env, self)}`
  rules.table_close = (tokens, idx, options, env, self) =>
    `${defaultTableClose(tokens, idx, options, env, self)}</div>`

  md.core.ruler.after('inline', 'rustgrid-media-figures', (state) => {
    const tokens = state.tokens
    for (let i = 0; i < tokens.length - 2; i += 1) {
      if (
        tokens[i].type !== 'paragraph_open' ||
        tokens[i + 1].type !== 'inline' ||
        tokens[i + 2].type !== 'paragraph_close'
      ) {
        continue
      }
      const children = tokens[i + 1].children ?? []
      if (children.length !== 1 || children[0].type !== 'image') continue

      const image = children[0]
      const src = image.attrGet('src') ?? ''
      const alt = (image.content || image.attrGet('alt') || '').trim()
      const title = image.attrGet('title') ?? ''
      if (!src) continue

      const caption = alt ? `<figcaption>${escapeHtml(alt)}</figcaption>` : ''
      const titleAttr = title ? ` title="${escapeHtml(title)}"` : ''
      const size = pngSize(state.env?.filePath, src)
      const sizeAttrs = size ? ` width="${size.width}" height="${size.height}"` : ''
      const html =
        `<figure class="rg-figure">` +
        `<img src="${escapeHtml(src)}" alt="${escapeHtml(alt)}"${titleAttr}${sizeAttrs} loading="lazy" decoding="async">` +
        `${caption}</figure>\n`

      const figure = new state.Token('html_block', '', 0)
      figure.content = html
      figure.block = true
      tokens.splice(i, 3, figure)
    }
  })
}
