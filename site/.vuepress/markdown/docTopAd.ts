/**
 * Inserts `<AdSlot slot="doc-top" />` after the page intro: the first paragraph that follows the
 * first H1. That keeps the title and the one-line summary together before the sponsor card.
 * Pages with `home: true` or `ads: false` in frontmatter, and pages without a H1 or an intro
 * paragraph, are left untouched.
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
    const h1Open = tokens.findIndex((token) => token.type === 'heading_open' && token.tag === 'h1')
    if (h1Open === -1) return

    let h1Close = h1Open + 1
    while (
      h1Close < tokens.length &&
      !(tokens[h1Close].type === 'heading_close' && tokens[h1Close].tag === 'h1')
    ) {
      h1Close += 1
    }
    if (h1Close >= tokens.length) return

    // Find the closing token of the first paragraph after the title. Intro paragraphs may
    // contain inline markup, so skip straight to the matching paragraph_close.
    let paragraphOpen = h1Close + 1
    while (paragraphOpen < tokens.length && tokens[paragraphOpen].type !== 'paragraph_open') {
      if (tokens[paragraphOpen].type === 'heading_open') return
      paragraphOpen += 1
    }
    if (paragraphOpen >= tokens.length) return

    let paragraphClose = paragraphOpen + 1
    while (paragraphClose < tokens.length && tokens[paragraphClose].type !== 'paragraph_close') {
      paragraphClose += 1
    }
    if (paragraphClose >= tokens.length) return

    const ad = new state.Token('html_block', '', 0)
    ad.content = '<AdSlot slot="doc-top" />\n'
    ad.block = true
    tokens.splice(paragraphClose + 1, 0, ad)
  })
}
