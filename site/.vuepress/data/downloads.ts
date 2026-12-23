// Download destinations for the docs site. The English site sends visitors to GitHub Releases;
// the Chinese site uses the CNB mirror, which is reachable where GitHub is not.

export type ReleaseSource = 'github' | 'cnb'

export const GITHUB_RELEASES_BASE = 'https://github.com/yisier/rustgrid/releases'
export const CNB_RELEASES_BASE = 'https://cnb.cool/yisier1/rustgrid/-/releases'

export const GITHUB_RELEASES_URL = `${GITHUB_RELEASES_BASE}/latest`
export const CNB_RELEASES_URL = `${CNB_RELEASES_BASE}/latest`

/** Which release host a link points at, or `undefined` for any other URL. */
export function releaseSource(href: string): ReleaseSource | undefined {
  const matches = (base: string) =>
    href === base || href.startsWith(`${base}/`) || href.startsWith(`${base}?`)
  if (matches(GITHUB_RELEASES_BASE)) return 'github'
  if (matches(CNB_RELEASES_BASE)) return 'cnb'
  return undefined
}
