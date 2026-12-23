// 51.LA traffic statistics for the docs site (https://yisier.github.io/rustgrid/).
//
// Nothing is loaded off the production host, and the SDK is injected only after the page has
// loaded: local `npm run dev` / preview visits never reach 51.LA, an unreachable or blocked SDK
// cannot delay the first paint or throw, and an English home page that the head redirect script
// bounces to /zh/ never initialises the SDK at all — so a redirected visit is counted once.
//
// `hashMode` makes the SDK report a pageview whenever the URL changes through
// history.pushState / replaceState / popstate / hashchange; that is how the single-page app's
// page turns are counted. `autoTrack` loads 51.LA's event SDK, which supplies LA.track for the
// click events below.

import { releaseSource } from './data/downloads'

const LA_ID = '3SBXkRjX0rFDCQVr'
const LA_CK = '3SBXkRjX0rFDCQVr'
const LA_SDK_URL = 'https://sdk.51.la/js-sdk-pro.min.js'
const LA_HOST = 'yisier.github.io'

const REPO_URL = 'https://github.com/yisier/rustgrid'

interface LaSdk {
  init?: (options: Record<string, unknown>) => void
  track?: (event: string, params?: Record<string, string>) => void
}

declare global {
  interface Window {
    LA?: LaSdk
  }
}

type EventParams = Record<string, string>

let started = false
const pending: Array<[string, EventParams]> = []
let flushTimer: number | undefined
let flushAttempts = 0

// LA.track only exists once the event SDK has finished loading; keep an early click for a few
// seconds and replay it once the function shows up.
function scheduleFlush(): void {
  if (flushTimer !== undefined) return
  flushTimer = window.setTimeout(() => {
    flushTimer = undefined
    const la = window.LA
    if (typeof la?.track === 'function') {
      for (const [event, params] of pending.splice(0)) la.track(event, params)
      return
    }
    if (pending.length > 0 && flushAttempts++ < 40) scheduleFlush()
  }, 250)
}

function report(event: string, params: EventParams): void {
  const la = window.LA
  if (typeof la?.track === 'function') {
    la.track(event, params)
    return
  }
  if (pending.length < 20) pending.push([event, params])
  scheduleFlush()
}

// The path alone identifies the page (it already carries /zh/ or the English prefix) and stays
// far below 51.LA's 64-character limit on event parameter values.
function clickEvent(anchor: HTMLAnchorElement): [string, EventParams] | undefined {
  const href = anchor.href
  const page = window.location.pathname
  const release = releaseSource(href)
  if (release) {
    const source = anchor.closest('.vp-hero-action-button')
      ? 'hero'
      : anchor.closest('.vp-navbar, .vp-sidebar')
        ? 'nav'
        : 'content'
    return ['download_click', { page, source, host: release }]
  }
  if (href === REPO_URL || href === `${REPO_URL}/`) {
    return ['repo_click', { page }]
  }
  return undefined
}

// One capturing listener covers every current and future link to GitHub Releases, the CNB mirror
// and the repository (hero button, navbar Download / GitHub items, links inside the guide pages).
function handleClick(event: MouseEvent): void {
  const target = event.target
  const anchor = target instanceof Element ? target.closest<HTMLAnchorElement>('a[href]') : null
  if (!anchor) return
  const click = clickEvent(anchor)
  if (click) report(click[0], click[1])
}

function loadSdk(): void {
  const script = document.createElement('script')
  script.id = 'LA_COLLECT'
  script.charset = 'UTF-8'
  script.async = true
  script.src = LA_SDK_URL
  script.onload = () => {
    window.LA?.init?.({ id: LA_ID, ck: LA_CK, autoTrack: true, hashMode: true })
  }
  document.head.appendChild(script)
}

/** Wire 51.LA into the docs site; a no-op outside the deployed site. */
export function initAnalytics(): void {
  if (typeof window === 'undefined' || typeof document === 'undefined') return
  if (started || window.location.hostname !== LA_HOST) return
  started = true

  document.addEventListener('click', handleClick, true)

  if (document.readyState === 'complete') {
    loadSdk()
  } else {
    window.addEventListener('load', loadSdk, { once: true })
  }
}
