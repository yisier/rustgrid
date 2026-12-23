// Download destinations for the docs site. The English site downloads directly from GitHub
// Releases; the Chinese site downloads from the CNB mirror, which is reachable where GitHub is not.

import releases from './releases.json'

export type ReleaseSource = 'github' | 'cnb'
export type AssetPlatform =
  | 'windows-x64'
  | 'windows-arm64'
  | 'macos-arm64'
  | 'macos-x64'
  | 'linux-x64'
  | 'linux-arm64'

export interface ReleaseAsset {
  file: string
  platform: string
  bytes: number
}

export const RELEASE_VERSION = releases.version
export const RELEASE_ASSETS = releases.assets as ReleaseAsset[]

export const GITHUB_RELEASES_BASE = 'https://github.com/yisier/rustgrid/releases'
export const CNB_RELEASES_BASE = 'https://cnb.cool/yisier1/rustgrid/-/releases'

export const GITHUB_RELEASES_URL = `${GITHUB_RELEASES_BASE}/latest`
export const CNB_RELEASES_URL = `${CNB_RELEASES_BASE}/latest`

export const PLATFORM_ORDER: AssetPlatform[] = [
  'windows-x64',
  'windows-arm64',
  'macos-arm64',
  'macos-x64',
  'linux-x64',
  'linux-arm64',
]
export const DEFAULT_PLATFORM: AssetPlatform = 'windows-x64'

const PLATFORM_ALTERNATION = PLATFORM_ORDER.join('|')
const ASSET_PATTERN = new RegExp(
  `RustGrid-[^/]+-(?:${PLATFORM_ALTERNATION})\\.(?:zip|tar\\.gz)`,
)
const ASSET_PLATFORM_PATTERN = new RegExp(`-(?:${PLATFORM_ALTERNATION})(?=\\.(?:zip|tar\\.gz))`)

/** Which release host a link points at, or `undefined` for any other URL. */
export function releaseSource(href: string): ReleaseSource | undefined {
  const matches = (base: string) =>
    href === base || href.startsWith(`${base}/`) || href.startsWith(`${base}?`)
  if (matches(GITHUB_RELEASES_BASE)) return 'github'
  if (matches(CNB_RELEASES_BASE)) return 'cnb'
  return undefined
}

export function assetForPlatform(platform: AssetPlatform): ReleaseAsset {
  const asset =
    RELEASE_ASSETS.find((candidate) => candidate.file.includes(`-${platform}.`)) ??
    RELEASE_ASSETS[0]
  if (!asset) throw new Error(`No release asset found for ${platform}`)
  return asset
}

/** Direct asset download URL (not the release page) for the current release data. */
export function directDownloadUrl(source: ReleaseSource, file: string): string {
  const base = source === 'github' ? GITHUB_RELEASES_BASE : CNB_RELEASES_BASE
  return `${base}/download/v${RELEASE_VERSION}/${encodeURIComponent(file)}`
}

export function platformDownloadUrl(source: ReleaseSource, platform: AssetPlatform): string {
  return directDownloadUrl(source, assetForPlatform(platform).file)
}

export function defaultDownloadUrl(source: ReleaseSource): string {
  return platformDownloadUrl(source, DEFAULT_PLATFORM)
}

export const GITHUB_DEFAULT_DOWNLOAD_URL = defaultDownloadUrl('github')
export const CNB_DEFAULT_DOWNLOAD_URL = defaultDownloadUrl('cnb')

function platformFromHints(
  osName: string,
  architecture?: string,
  bitness?: string,
): AssetPlatform {
  const os = osName.toLowerCase()
  const arch = `${architecture ?? ''} ${bitness ?? ''}`.toLowerCase()
  const arm = /arm|aarch64/.test(arch)
  const x86 = /x86|amd64|x64/.test(arch)

  if (os.includes('mac') || os.includes('darwin')) {
    return x86 && !arm ? 'macos-x64' : 'macos-arm64'
  }
  if (os.includes('win')) return arm ? 'windows-arm64' : 'windows-x64'
  if (os.includes('linux')) return arm ? 'linux-arm64' : 'linux-x64'
  return DEFAULT_PLATFORM
}

interface UserAgentDataLike {
  platform?: string
  architecture?: string
  bitness?: string
  getHighEntropyValues?: (hints: string[]) => Promise<{
    platform?: string
    architecture?: string
    bitness?: string
  }>
}

/** Best-effort platform detection for the direct-download buttons. */
export async function detectPlatform(): Promise<AssetPlatform> {
  if (typeof navigator === 'undefined') return DEFAULT_PLATFORM

  const nav = navigator as Navigator & {
    userAgentData?: UserAgentDataLike
    platform?: string
  }
  const data = nav.userAgentData

  if (data?.getHighEntropyValues) {
    try {
      const high = await data.getHighEntropyValues(['architecture', 'bitness', 'platform'])
      return platformFromHints(
        high.platform ?? data.platform ?? nav.platform ?? nav.userAgent,
        high.architecture ?? data.architecture,
        high.bitness ?? data.bitness,
      )
    } catch {
      /* fall back to the low-entropy / user-agent hints */
    }
  }

  const hints = `${data?.platform ?? ''} ${nav.platform ?? ''} ${nav.userAgent ?? ''}`.toLowerCase()
  if (hints.includes('mac') || hints.includes('darwin')) return 'macos-arm64'
  if (hints.includes('win')) return /arm/.test(hints) ? 'windows-arm64' : 'windows-x64'
  if (hints.includes('linux')) {
    return /aarch64|arm64|armv/.test(hints) ? 'linux-arm64' : 'linux-x64'
  }
  return DEFAULT_PLATFORM
}

/**
 * Rewrite non-menu direct-download links (hero, navbar, size table call-to-action) to the
 * visitor's detected platform. The dropdown items in `DownloadMenu.vue` stay fixed.
 */
export async function applyDetectedDownloadLinks(): Promise<void> {
  if (typeof document === 'undefined') return
  const platform = await detectPlatform()
  for (const anchor of document.querySelectorAll<HTMLAnchorElement>('a[href]')) {
    if (anchor.closest('.rg-download')) continue
    const href = anchor.getAttribute('href')
    if (!href || !href.includes('/releases/download/')) continue
    const file = href.match(ASSET_PATTERN)?.[0]
    if (!file || file.includes(`-${platform}.`)) continue
    const detectedFile = file.replace(ASSET_PLATFORM_PATTERN, `-${platform}`)
    anchor.setAttribute('href', href.replace(file, detectedFile))
  }
}
