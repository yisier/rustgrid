/**
 * Inserts `<AdSlot slot="doc-top" />` right after the page's first H1, so the top ad sits under
 * the article title instead of above it. Pages with `home: true` or `ads: false` in frontmatter,
 * and pages without an H1, are left untouched.
 */

interface MarkdownToken {
  type: string
  tag: string
  content: string
  block: boolean
}

interface MarkdownState {
  tokens: MarkdownToken[]
  Token: new (type: string, tag: string, nesting: number) => MarkdownToken
  env?: {
    frontmatter?: Record<string, unknown>
  }
}

interface MarkdownRenderer {
  core: {
    ruler: {
      after: (
        afterName: string,
        ruleName: string,
        fn: (state: MarkdownState) => void,
      ) => void
    }
  }
}

export function docTopAdPlugin(md: MarkdownRenderer): void {
  md.core.ruler.after('inline', 'rustgrid-doc-top-ad', (state) => {
    const frontmatter = state.env?.frontmatter ?? {}
    if (frontmatter.home === true || frontmatter.ads === false) return

    const tokens = state.tokens
    for (let i = 0; i < tokens.length; i += 1) {
      const token = tokens[i]
      if (token.type !== 'heading_open' || token.tag !== 'h1') continue

      let end = i + 1
      while (
        end < tokens.length &&
        !(tokens[end].type === 'heading_close' && tokens[end].tag === 'h1')
      ) {
        end += 1
      }
      if (end >= tokens.length) return

      const ad = new state.Token('html_block', '', 0)
      ad.content = '<AdSlot slot="doc-top" />\n'
      ad.block = true
      tokens.splice(end + 1, 0, ad)
      return
    }
  })
}
