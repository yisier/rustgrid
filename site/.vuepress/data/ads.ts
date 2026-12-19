/**
 * Sponsor cards shown on the docs site.
 *
 * Adding a sponsor:
 *   1. Append a campaign below with copy for each language it runs in (`zh` / `en`), and use
 *      `locales` to limit it to one language (omit `locales` to show it in both).
 *   2. Put its artwork under `site/.vuepress/public/ads/` and reference it as `/ads/<file>`.
 *   3. Set `start` / `end` (YYYY-MM-DD, both optional) to schedule it, or `weight` to favour it
 *      when several campaigns share a slot.
 *
 * Turning a slot off: set `enabled: false` in `adSlots`.
 * Opting one page out: add `ads: false` to its frontmatter.
 *
 * Campaigns marked `devOnly` appear under `npm run dev` only and are omitted from production builds.
 */

export type AdSlotId = 'home' | 'doc-top' | 'doc-bottom'

export type AdLocale = 'en' | 'zh'

export interface AdCopy {
  title: string
  text: string
  cta: string
}

export interface AdCampaign {
  id: string
  slots: AdSlotId[]
  sponsor: string
  /** `https://…` or a site-relative path such as `/guide/install.html`. */
  url: string
  /** `/ads/<file>` under `site/.vuepress/public/`, or an absolute `https://` image URL. */
  image?: string
  /** Languages this campaign runs in; defaults to both. */
  locales?: AdLocale[]
  /** Rotation weight among campaigns of the same slot; defaults to 1. */
  weight?: number
  /** First and last day shown (YYYY-MM-DD, inclusive); leave empty for no limit. */
  start?: string
  end?: string
  /** Local preview only: omitted from production builds. */
  devOnly?: boolean
  en?: AdCopy
  zh?: AdCopy
}

export const adSlots: Record<AdSlotId, { enabled: boolean }> = {
  home: { enabled: true },
  'doc-top': { enabled: true },
  'doc-bottom': { enabled: true },
}

export const campaigns: AdCampaign[] = [
  {
    id: 'rainyun',
    slots: ['home', 'doc-top', 'doc-bottom'],
    locales: ['zh'],
    sponsor: '雨云',
    url: 'https://www.rainyun.com/MjY0MzY1_',
    image: '/ads/rainyun.png',
    weight: 1,
    zh: {
      title: '国内便宜稳定的云服务器，首月 5 折',
      text: '500M 带宽，高仿物理机，云服务器 15 元起，通过此链接注册首月 5 折。',
      cta: '立即注册',
    },
  },
]
