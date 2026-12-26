<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { Content, RouteLink, onContentUpdated, useRoute, withBase } from 'vuepress/client'
import AdSlot from '../components/AdSlot.vue'
import RgIcon from '../components/RgIcon.vue'
import SiteFooter from '../components/SiteFooter.vue'
import releases from '../data/releases.json'
import { GUIDE_GROUPS, normalizePath, type Locale } from '../data/navigation'

const props = defineProps<{ sidebarOpen: boolean }>()
const emit = defineEmits<{ (event: 'close-sidebar'): void }>()

const route = useRoute()

const zh = computed(() => route.path === '/zh' || route.path.startsWith('/zh/'))
const locale = computed<Locale>(() => (zh.value ? 'zh' : 'en'))
const groups = computed(() => GUIDE_GROUPS[locale.value])
const version = releases.version
const issuesUrl = 'https://github.com/yisier/rustgrid/issues'
const homeHref = computed(() => withBase(zh.value ? '/zh/' : '/'))

const normalizedRoute = computed(() => normalizePath(route.path))
const flatItems = computed(() =>
  groups.value.flatMap((group) => group.items.map((item) => ({ ...item, group: group.text }))),
)
const currentIndex = computed(() =>
  flatItems.value.findIndex((item) => normalizePath(item.link) === normalizedRoute.value),
)
const currentItem = computed(() =>
  currentIndex.value >= 0 ? flatItems.value[currentIndex.value] : undefined,
)
const currentGroup = computed(() =>
  groups.value.find((group) =>
    group.items.some((item) => normalizePath(item.link) === normalizedRoute.value),
  ),
)
const prev = computed(() => (currentIndex.value > 0 ? flatItems.value[currentIndex.value - 1] : undefined))
const next = computed(() =>
  currentIndex.value >= 0 && currentIndex.value < flatItems.value.length - 1
    ? flatItems.value[currentIndex.value + 1]
    : undefined,
)

interface TocItem {
  level: number
  title: string
  slug: string
  link: string
}

/** Read h2/h3 headings straight from the rendered article so the TOC always matches the DOM. */
function scanToc(): TocItem[] {
  const root = contentRef.value
  if (!root) return []
  return Array.from(root.querySelectorAll<HTMLElement>('h2[id], h3[id]')).map((heading) => ({
    level: heading.tagName === 'H2' ? 2 : 3,
    title: (heading.textContent ?? '').trim(),
    slug: heading.id,
    link: `#${heading.id}`,
  }))
}

const tocItems = ref<TocItem[]>([])
const activeSlug = ref('')
const progress = ref(0)
const contentRef = ref<HTMLElement | null>(null)

let frame = 0
let lastPath = ''

function byId(slug: string): HTMLElement | null {
  try {
    return document.getElementById(slug) ?? document.getElementById(decodeURIComponent(slug))
  } catch {
    return document.getElementById(slug)
  }
}

function measure(): void {
  if (typeof window === 'undefined') return
  const doc = document.documentElement
  const max = doc.scrollHeight - window.innerHeight
  progress.value = max > 0 ? Math.min(1, Math.max(0, window.scrollY / max)) : 0

  const items = tocItems.value
  if (!items.length) {
    activeSlug.value = ''
    return
  }

  let current = items[0].slug
  for (const item of items) {
    const el = byId(item.slug)
    if (el && el.getBoundingClientRect().top <= 124) current = item.slug
  }
  if (max > 0 && window.scrollY >= max - 2) current = items[items.length - 1].slug
  activeSlug.value = current
}

function requestMeasure(): void {
  if (typeof window === 'undefined' || frame) return
  frame = window.requestAnimationFrame(() => {
    frame = 0
    measure()
  })
}

function scrollTop(): void {
  const reduce = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches
  window.scrollTo({ top: 0, behavior: reduce ? 'auto' : 'smooth' })
}

/** Land hash targets below the sticky header, including on a cold load with a #hash URL. */
function alignHash(): void {
  const hash = route.hash || window.location.hash
  if (!hash) return
  const el = byId(decodeURIComponent(hash.slice(1)))
  if (!el) return
  const top = Math.max(0, Math.round(el.getBoundingClientRect().top + window.scrollY - 92))
  if (Math.abs(window.scrollY - top) > 2) window.scrollTo({ top, behavior: 'auto' })
  activeSlug.value = el.id
}

function scrollToId(id: string, smooth: boolean, href: string): void {
  const el = byId(id)
  if (!el) return
  activeSlug.value = el.id
  try {
    window.history.replaceState(window.history.state, '', href)
  } catch {
    /* history is unavailable in some embedded views */
  }
  const reduce = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches
  const top = Math.max(0, Math.round(el.getBoundingClientRect().top + window.scrollY - 92))
  window.scrollTo({ top, behavior: reduce || !smooth ? 'auto' : 'smooth' })
}

function onTocClick(item: TocItem, event: MouseEvent): void {
  event.preventDefault()
  scrollToId(item.slug, true, item.link)
}

/** Keep in-article hash links (heading anchors, cross references) clear of the sticky header. */
function onContentClick(event: MouseEvent): void {
  const target = event.target instanceof Element ? event.target : null
  const anchor = target?.closest<HTMLAnchorElement>('a[href^="#"]')
  if (!anchor) return
  const href = anchor.getAttribute('href') ?? ''
  let id = href.slice(1)
  try {
    id = decodeURIComponent(id)
  } catch {
    /* keep the raw fragment */
  }
  if (!byId(id)) return
  event.preventDefault()
  scrollToId(id, true, href)
}

onMounted(() => {
  lastPath = route.path
  window.addEventListener('scroll', requestMeasure, { passive: true })
  window.addEventListener('resize', requestMeasure, { passive: true })
  nextTick(() => {
    tocItems.value = scanToc()
    measure()
    window.requestAnimationFrame(() => {
      alignHash()
      measure()
    })
  })
})

onBeforeUnmount(() => {
  window.removeEventListener('scroll', requestMeasure)
  window.removeEventListener('resize', requestMeasure)
  if (frame) window.cancelAnimationFrame(frame)
})

watch(
  () => route.path,
  (path) => {
    if (path === lastPath) return
    lastPath = path
    progress.value = 0
    activeSlug.value = ''
    nextTick(() => {
      tocItems.value = scanToc()
      requestMeasure()
      alignHash()
    })
  },
)

onContentUpdated((reason) => {
  if (reason === 'beforeUnmount') return
  nextTick(() => {
    tocItems.value = scanToc()
    requestMeasure()
    window.requestAnimationFrame(() => {
      alignHash()
      measure()
    })
  })
})

watch(tocItems, () => {
  nextTick(() => requestMeasure())
})
</script>

<template>
  <div class="rg-docs">
    <div class="rg-docs__progress" :style="{ transform: `scaleX(${progress})` }" aria-hidden="true" />
    <div class="rg-docs__scrim" :class="{ 'is-open': props.sidebarOpen }" @click="emit('close-sidebar')" />

    <div class="rg-docs__layout">
      <aside class="rg-docs__sidebar" :class="{ 'is-open': props.sidebarOpen }" :aria-label="zh ? '文档导航' : 'Documentation'">
        <div class="rg-side-head">
          <span class="rg-side-head__label">{{ zh ? '用户指南' : 'User guide' }}</span>
          <span class="rg-side-head__version">v{{ version }}</span>
        </div>

        <nav class="rg-side-groups">
          <section v-for="group in groups" :key="group.id" class="rg-side-group">
            <h3>{{ group.text }}</h3>
            <ul>
              <li v-for="item in group.items" :key="item.link">
                <RouteLink
                  class="rg-side-link"
                  :class="{ 'is-active': item.link === currentItem?.link }"
                  :to="item.link"
                  :aria-current="item.link === currentItem?.link ? 'page' : undefined"
                  @click="emit('close-sidebar')"
                >
                  {{ item.text }}
                </RouteLink>
              </li>
            </ul>
          </section>
        </nav>

        <div class="rg-side-card">
          <span>{{ zh ? '文档没有覆盖到？' : 'Missing something?' }}</span>
          <a :href="issuesUrl" target="_blank" rel="noopener noreferrer">
            {{ zh ? '在 GitHub 提 issue' : 'Open an issue' }}
            <RgIcon name="arrow-up-right" :size="13" />
          </a>
        </div>
      </aside>

      <main class="rg-docs__main">
        <nav class="rg-breadcrumb" :aria-label="zh ? '面包屑导航' : 'Breadcrumb'">
          <a :href="homeHref">{{ zh ? '首页' : 'Home' }}</a>
          <RgIcon name="chevron-right" :size="11" />
          <span>{{ currentGroup?.text ?? (zh ? '指南' : 'Guide') }}</span>
          <template v-if="currentItem">
            <RgIcon name="chevron-right" :size="11" />
            <span class="rg-breadcrumb__current" aria-current="page">{{ currentItem.text }}</span>
          </template>
        </nav>

        <article class="rg-article">
          <div ref="contentRef" vp-content class="rg-prose" @click="onContentClick">
            <Content />
          </div>
          <AdSlot slot="doc-bottom" />
        </article>

        <nav class="rg-prevnext" :aria-label="zh ? '上一篇与下一篇' : 'Previous and next pages'">
          <RouteLink v-if="prev" :to="prev.link" class="rg-prevnext__link rg-prevnext__link--prev">
            <span class="rg-prevnext__dir"><RgIcon name="arrow-left" :size="13" /> {{ zh ? '上一篇' : 'Previous' }}</span>
            <span class="rg-prevnext__title">{{ prev.text }}</span>
            <span class="rg-prevnext__group">{{ prev.group }}</span>
          </RouteLink>
          <span v-else class="rg-prevnext__spacer" />

          <RouteLink v-if="next" :to="next.link" class="rg-prevnext__link rg-prevnext__link--next">
            <span class="rg-prevnext__dir">{{ zh ? '下一篇' : 'Next' }} <RgIcon name="arrow-right" :size="13" /></span>
            <span class="rg-prevnext__title">{{ next.text }}</span>
            <span class="rg-prevnext__group">{{ next.group }}</span>
          </RouteLink>
        </nav>

        <SiteFooter compact />
      </main>

      <aside v-if="tocItems.length" class="rg-docs__toc" :aria-label="zh ? '本页目录' : 'Table of contents'">
        <div class="rg-toc">
          <p class="rg-toc__title">{{ zh ? '本页目录' : 'On this page' }}</p>
          <ul>
            <li v-for="item in tocItems" :key="item.slug" :class="`is-level-${item.level}`">
              <a
                :href="item.link"
                :class="{ 'is-active': activeSlug === item.slug }"
                :aria-current="activeSlug === item.slug ? 'location' : undefined"
                @click="onTocClick(item, $event)"
              >
                {{ item.title }}
              </a>
            </li>
          </ul>
          <button type="button" class="rg-toc__top" @click="scrollTop">
            {{ zh ? '回到顶部' : 'Back to top' }} <span aria-hidden="true">&uarr;</span>
          </button>
        </div>
      </aside>
    </div>
  </div>
</template>

<style scoped>
.rg-docs {
  position: relative;
  min-height: calc(100vh - 64px);
  background: var(--rg-bg);
}

.rg-docs__progress {
  position: fixed;
  top: 64px;
  right: 0;
  left: 0;
  z-index: 79;
  height: 2px;
  background: linear-gradient(90deg, var(--rg-accent), #f59e0b);
  transform-origin: 0 50%;
  pointer-events: none;
}

.rg-docs__scrim {
  display: none;
}

.rg-docs__layout {
  display: grid;
  grid-template-columns: 232px minmax(0, 1fr) 196px;
  column-gap: 40px;
  align-items: start;
  width: 100%;
  max-width: var(--rg-container);
  margin: 0 auto;
  padding: 0 24px;
}

/* Sidebar */
.rg-docs__sidebar {
  position: sticky;
  top: 64px;
  align-self: start;
  height: calc(100vh - 64px);
  height: calc(100dvh - 64px);
  padding: 28px 18px 44px 0;
  overflow-y: auto;
  border-right: 1px solid var(--rg-line);
  scrollbar-width: thin;
  scrollbar-color: var(--rg-line-strong) transparent;
}

.rg-side-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding-right: 4px;
  margin-bottom: 24px;
}

.rg-side-head__label {
  color: var(--rg-ink);
  font-size: 12px;
  font-weight: 680;
  letter-spacing: 0.01em;
}

.rg-side-head__version {
  padding: 2px 7px;
  border: 1px solid var(--rg-line);
  border-radius: 999px;
  color: var(--rg-muted);
  font-family: var(--rg-font-mono);
  font-size: 9.5px;
  line-height: 1.5;
}

.rg-side-groups {
  display: flex;
  flex-direction: column;
  gap: 22px;
}

.rg-side-group h3 {
  margin: 0 0 6px;
  padding: 0 10px;
  color: var(--rg-faint);
  font-family: var(--rg-font-mono);
  font-size: 9.5px;
  font-weight: 600;
  letter-spacing: 0.09em;
  line-height: 1.5;
  text-transform: uppercase;
}

.rg-side-group ul {
  display: flex;
  flex-direction: column;
  gap: 1px;
  margin: 0;
  padding: 0;
  list-style: none;
}

.rg-side-link {
  position: relative;
  display: block;
  padding: 7px 10px 7px 12px;
  border-radius: 7px;
  color: var(--rg-muted);
  font-size: 13px;
  font-weight: 460;
  line-height: 1.45;
  text-decoration: none;
  transition:
    color 0.14s ease,
    background-color 0.14s ease;
}

.rg-side-link:hover {
  background: var(--rg-hover);
  color: var(--rg-ink);
  text-decoration: none;
}

.rg-side-link.is-active {
  background: var(--rg-accent-soft);
  color: var(--rg-accent-text);
  font-weight: 620;
}

.rg-side-link.is-active::before {
  content: '';
  position: absolute;
  top: 50%;
  left: 3px;
  width: 3px;
  height: 14px;
  margin-top: -7px;
  border-radius: 999px;
  background: var(--rg-accent);
}

.rg-side-card {
  display: flex;
  flex-direction: column;
  gap: 4px;
  margin-top: 28px;
  margin-right: 2px;
  padding: 12px 13px;
  border: 1px solid var(--rg-line);
  border-radius: 10px;
  background: var(--rg-surface);
  color: var(--rg-faint);
  font-size: 11px;
  line-height: 1.5;
}

.rg-side-card a {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  color: var(--rg-ink);
  font-size: 12px;
  font-weight: 600;
  text-decoration: none;
}

.rg-side-card a:hover {
  color: var(--rg-accent-text);
  text-decoration: none;
}

/* Main column */
.rg-docs__main {
  min-width: 0;
  padding: 30px 0 44px;
}

.rg-breadcrumb {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  margin-bottom: 22px;
  color: var(--rg-faint);
  font-family: var(--rg-font-mono);
  font-size: 10px;
  line-height: 1.4;
}

.rg-breadcrumb a {
  color: var(--rg-muted);
  text-decoration: none;
}

.rg-breadcrumb a:hover {
  color: var(--rg-accent-text);
}

.rg-breadcrumb__current {
  color: var(--rg-ink);
  font-weight: 600;
}

.rg-article {
  min-width: 0;
}

/* Prev / next */
.rg-prevnext {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 12px;
  margin-top: 44px;
}

.rg-prevnext__link {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
  padding: 14px 16px;
  border: 1px solid var(--rg-line);
  border-radius: 12px;
  background: var(--rg-surface);
  text-decoration: none;
  transition:
    border-color 0.16s ease,
    box-shadow 0.16s ease,
    transform 0.16s ease;
}

.rg-prevnext__link:hover {
  border-color: var(--rg-line-strong);
  box-shadow: var(--rg-shadow-sm);
  text-decoration: none;
  transform: translateY(-1px);
}

.rg-prevnext__link--next {
  align-items: flex-end;
  text-align: right;
}

.rg-prevnext__dir {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  color: var(--rg-faint);
  font-family: var(--rg-font-mono);
  font-size: 9.5px;
  font-weight: 500;
  letter-spacing: 0.06em;
  text-transform: uppercase;
}

.rg-prevnext__title {
  color: var(--rg-ink);
  font-size: 14px;
  font-weight: 640;
  line-height: 1.4;
}

.rg-prevnext__link:hover .rg-prevnext__title {
  color: var(--rg-accent-text);
}

.rg-prevnext__group {
  color: var(--rg-faint);
  font-size: 11px;
}

/* Table of contents */
.rg-docs__toc {
  position: sticky;
  top: 64px;
  align-self: start;
  max-height: calc(100vh - 64px);
  padding: 34px 0 36px;
  overflow-y: auto;
}

.rg-toc__title {
  margin: 0 0 12px;
  color: var(--rg-faint);
  font-family: var(--rg-font-mono);
  font-size: 9.5px;
  font-weight: 600;
  letter-spacing: 0.1em;
  text-transform: uppercase;
}

.rg-toc ul {
  margin: 0;
  padding: 0;
  border-left: 1px solid var(--rg-line);
  list-style: none;
}

.rg-toc a {
  display: block;
  margin-left: -1px;
  padding: 5px 0 5px 13px;
  border-left: 2px solid transparent;
  color: var(--rg-muted);
  font-size: 12px;
  line-height: 1.5;
  text-decoration: none;
  transition:
    color 0.14s ease,
    border-color 0.14s ease;
}

.rg-toc li.is-level-3 a {
  padding-left: 24px;
  font-size: 11.5px;
  color: var(--rg-faint);
}

.rg-toc a:hover {
  color: var(--rg-ink);
  text-decoration: none;
}

.rg-toc a.is-active {
  border-left-color: var(--rg-accent);
  color: var(--rg-accent-text);
  font-weight: 600;
}

.rg-toc__top {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  margin-top: 18px;
  padding: 0;
  border: 0;
  background: transparent;
  color: var(--rg-faint);
  font-family: inherit;
  font-size: 11.5px;
  cursor: pointer;
}

.rg-toc__top:hover {
  color: var(--rg-accent-text);
}

@media (max-width: 1220px) {
  .rg-docs__layout {
    grid-template-columns: 232px minmax(0, 760px);
    justify-content: center;
  }

  .rg-docs__toc {
    display: none;
  }
}

@media (max-width: 1020px) {
  .rg-docs__layout {
    grid-template-columns: minmax(0, 760px);
    justify-content: center;
  }

  .rg-docs__sidebar {
    position: fixed;
    top: 64px;
    bottom: 0;
    left: 0;
    z-index: 75;
    width: min(320px, 86vw);
    height: calc(100vh - 64px);
    height: calc(100dvh - 64px);
    padding: 24px 20px 40px;
    overflow-y: auto;
    border-right: 1px solid var(--rg-line);
    background: var(--rg-surface);
    box-shadow: var(--rg-shadow-lg);
    transform: translateX(-102%);
    transition: transform 0.22s cubic-bezier(0.22, 1, 0.36, 1);
  }

  .rg-docs__sidebar.is-open {
    transform: translateX(0);
  }

  .rg-docs__scrim {
    position: fixed;
    inset: 64px 0 0;
    z-index: 70;
    display: block;
    background: rgb(12 10 9 / 42%);
    opacity: 0;
    pointer-events: none;
    transition: opacity 0.18s ease;
    backdrop-filter: blur(2px);
  }

  .rg-docs__scrim.is-open {
    opacity: 1;
    pointer-events: auto;
  }

  .rg-docs__main {
    padding-top: 26px;
  }
}

@media (max-width: 820px) {
  .rg-docs__layout {
    padding: 0 20px;
  }

  .rg-prevnext {
    grid-template-columns: minmax(0, 1fr);
  }

  .rg-prevnext__spacer {
    display: none;
  }

  .rg-prevnext__link--next {
    align-items: flex-start;
    text-align: left;
  }
}

@media (max-width: 560px) {
  .rg-docs__layout {
    padding: 0 16px;
  }

  .rg-docs__main {
    padding-top: 20px;
  }

  .rg-breadcrumb {
    margin-bottom: 16px;
  }
}

@media (prefers-reduced-motion: reduce) {
  .rg-docs__sidebar,
  .rg-docs__scrim,
  .rg-side-link,
  .rg-prevnext__link,
  .rg-toc a {
    transition: none;
  }
}
</style>
