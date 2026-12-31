<script setup lang="ts">
import { computed } from 'vue'
import { useRoute, withBase } from 'vuepress/client'
import { useDarkMode } from '@vuepress/theme-default/client'
import { RELEASE_VERSION } from '../data/downloads'
import RgIcon from './RgIcon.vue'

const props = defineProps<{
  isHome: boolean
  menuOpen: boolean
}>()

const emit = defineEmits<{
  (event: 'toggle-menu'): void
  (event: 'close-menu'): void
}>()

const route = useRoute()
const isDark = useDarkMode()

const zh = computed(() => route.path === '/zh' || route.path.startsWith('/zh/'))

const homeHref = computed(() => withBase(zh.value ? '/zh/' : '/'))
const guideHref = computed(() => withBase(zh.value ? '/zh/guide/install.html' : '/guide/install.html'))
const repoUrl = 'https://github.com/yisier/rustgrid'

const navItems = computed(() => [
  {
    label: zh.value ? '指南' : 'Guide',
    href: guideHref.value,
    active: !props.isHome,
  },
  {
    label: zh.value ? '功能' : 'Features',
    href: `${homeHref.value}#features`,
    active: false,
  },
  {
    label: zh.value ? '性能' : 'Benchmarks',
    href: `${homeHref.value}#benchmark`,
    active: false,
  },
  {
    label: zh.value ? '下载' : 'Download',
    href: `${homeHref.value}#download`,
    active: false,
  },
])

/** Remember the language the visitor explicitly picked, so the head redirect allows the switch. */
function rememberLocale(target: 'zh' | 'en') {
  try {
    window.localStorage.setItem('rg-locale', target)
  } catch {
    /* storage unavailable: the link still navigates */
  }
}

/** Keep the current page and hash when switching languages. */
function languageHref(target: 'zh' | 'en'): string {
  let path = route.path || '/'
  path = path.replace(/^\/zh(?=\/|$)/, '') || '/'
  if (target === 'zh') path = path === '/' ? '/zh/' : `/zh${path}`
  else if (path === '') path = '/'
  const hash = route.hash || ''
  return withBase(`${path}${hash}`)
}

const themeLabel = computed(() =>
  isDark.value
    ? zh.value
      ? '切换到浅色模式'
      : 'Switch to light mode'
    : zh.value
      ? '切换到深色模式'
      : 'Switch to dark mode',
)

const menuLabel = computed(() => {
  if (props.isHome) {
    if (props.menuOpen) return zh.value ? '关闭菜单' : 'Close menu'
    return zh.value ? '打开菜单' : 'Open menu'
  }
  return props.menuOpen
    ? zh.value
      ? '关闭文档目录'
      : 'Close documentation menu'
    : zh.value
      ? '打开文档目录'
      : 'Open documentation menu'
})

function close() {
  emit('close-menu')
}

/** On the home page, hash links scroll with the sticky header offset instead of jumping under it. */
function onNavClick(event: MouseEvent, href: string): void {
  if (!props.isHome) return
  const url = new URL(href, window.location.href)
  const id = decodeURIComponent(url.hash.slice(1))
  if (!id) return
  const target = document.getElementById(id)
  if (!target) return
  event.preventDefault()
  emit('close-menu')
  const top = Math.max(0, Math.round(target.getBoundingClientRect().top + window.scrollY - 64))
  const reduce = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches
  try {
    window.history.replaceState(window.history.state, '', href)
  } catch {
    /* history is unavailable in some embedded views */
  }
  window.scrollTo({ top, behavior: reduce ? 'auto' : 'smooth' })
}
</script>

<template>
  <header class="rg-header">
    <div class="rg-header__inner">
      <a class="rg-brand" :href="homeHref" :aria-label="zh ? 'RustGrid 首页' : 'RustGrid home'" @click="close">
        <img class="rg-brand__logo" :src="withBase('/images/logo.png')" alt="" width="32" height="32" />
        <span class="rg-brand__name">RustGrid</span>
        <span class="rg-brand__version">v{{ RELEASE_VERSION }}</span>
      </a>

      <nav class="rg-nav" :aria-label="zh ? '主导航' : 'Main navigation'">
        <a
          v-for="item in navItems"
          :key="item.href"
          class="rg-nav__link"
          :class="{ 'is-active': item.active }"
          :href="item.href"
          @click="onNavClick($event, item.href)"
        >
          {{ item.label }}
        </a>
      </nav>

      <div class="rg-header__actions">
        <div class="rg-lang" role="group" :aria-label="zh ? '切换语言' : 'Switch language'">
          <a
            class="rg-lang__item"
            :class="{ 'is-active': !zh }"
            :href="languageHref('en')"
            hreflang="en"
            lang="en"
            :aria-current="!zh ? 'true' : undefined"
            @click="rememberLocale('en')"
            >EN</a
          >
          <a
            class="rg-lang__item"
            :class="{ 'is-active': zh }"
            :href="languageHref('zh')"
            hreflang="zh-CN"
            lang="zh-CN"
            :aria-current="zh ? 'true' : undefined"
            @click="rememberLocale('zh')"
            >中文</a
          >
        </div>

        <button
          type="button"
          class="rg-icon-btn"
          :title="themeLabel"
          :aria-label="themeLabel"
          @click="isDark = !isDark"
        >
          <RgIcon :name="isDark ? 'sun' : 'moon'" :size="17" />
        </button>

        <a
          class="rg-icon-btn rg-header__github"
          :href="repoUrl"
          target="_blank"
          rel="noopener noreferrer"
          :title="zh ? '在 GitHub 查看源码' : 'View source on GitHub'"
          :aria-label="zh ? '在 GitHub 查看源码' : 'View source on GitHub'"
        >
          <RgIcon name="github" :size="18" />
        </a>

        <button
          type="button"
          class="rg-icon-btn rg-header__menu"
          :class="{ 'is-open': menuOpen }"
          :aria-label="menuLabel"
          :aria-expanded="menuOpen"
          @click="emit('toggle-menu')"
        >
          <RgIcon :name="menuOpen ? 'x' : 'menu'" :size="20" />
        </button>
      </div>
    </div>

    <template v-if="isHome">
      <div v-if="menuOpen" class="rg-mobile-backdrop" @click="close" />
      <Transition name="rg-mobile-nav">
        <div v-if="menuOpen" class="rg-mobile-nav">
          <nav class="rg-mobile-nav__links" :aria-label="zh ? '主导航' : 'Main navigation'">
            <a
              v-for="item in navItems"
              :key="item.href"
              :href="item.href"
              @click="onNavClick($event, item.href)"
            >
              <span>{{ item.label }}</span>
              <RgIcon name="arrow-up-right" :size="17" />
            </a>
          </nav>
          <div class="rg-mobile-nav__foot">
            <a :href="repoUrl" target="_blank" rel="noopener noreferrer">
              <RgIcon name="github" :size="17" />
              GitHub
            </a>
            <span>v{{ RELEASE_VERSION }} · Apache-2.0</span>
          </div>
        </div>
      </Transition>
    </template>
  </header>
</template>

<style scoped>
.rg-header {
  position: sticky;
  top: 0;
  z-index: 80;
  border-bottom: 1px solid var(--rg-line);
  background: var(--rg-header-bg);
  backdrop-filter: saturate(1.5) blur(18px);
  -webkit-backdrop-filter: saturate(1.5) blur(18px);
}

.rg-header__inner {
  display: flex;
  align-items: center;
  gap: 24px;
  width: 100%;
  max-width: var(--rg-container);
  height: 64px;
  margin: 0 auto;
  padding: 0 24px;
}

.rg-brand {
  display: inline-flex;
  align-items: center;
  gap: 10px;
  flex: none;
  color: var(--rg-ink);
  text-decoration: none;
}

.rg-brand:hover {
  color: var(--rg-ink);
  text-decoration: none;
}

.rg-brand__logo {
  width: 32px;
  height: 32px;
  border-radius: 8px;
  box-shadow: 0 2px 6px rgb(230 80 18 / 22%);
}

.rg-brand__name {
  font-size: 17px;
  font-weight: 760;
  letter-spacing: -0.025em;
}

.rg-brand__version {
  margin-left: 2px;
  padding: 2px 7px;
  border: 1px solid var(--rg-line);
  border-radius: 999px;
  color: var(--rg-muted);
  font-family: var(--rg-font-mono);
  font-size: 10.5px;
  font-weight: 500;
  letter-spacing: 0;
  line-height: 1.5;
}

.rg-nav {
  display: flex;
  align-items: center;
  gap: 4px;
  margin-left: 12px;
}

.rg-nav__link {
  position: relative;
  padding: 7px 12px;
  border-radius: 8px;
  color: var(--rg-muted);
  font-size: 13.5px;
  font-weight: 540;
  line-height: 1.4;
  text-decoration: none;
  transition:
    color 0.16s ease,
    background-color 0.16s ease;
}

.rg-nav__link:hover {
  color: var(--rg-ink);
  background: var(--rg-hover);
  text-decoration: none;
}

.rg-nav__link.is-active {
  color: var(--rg-ink);
  background: var(--rg-hover);
}

.rg-nav__link.is-active::after {
  content: '';
  position: absolute;
  left: 50%;
  bottom: 1px;
  width: 4px;
  height: 4px;
  margin-left: -2px;
  border-radius: 50%;
  background: var(--rg-accent);
}

.rg-header__actions {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-left: auto;
}

.rg-lang {
  display: inline-flex;
  align-items: center;
  gap: 1px;
  height: 32px;
  margin-right: 4px;
  padding: 3px;
  border: 1px solid var(--rg-line);
  border-radius: 9px;
  background: var(--rg-surface);
}

.rg-lang__item {
  display: inline-grid;
  place-items: center;
  height: 24px;
  min-width: 30px;
  padding: 0 7px;
  border-radius: 6px;
  color: var(--rg-muted);
  font-size: 11.5px;
  font-weight: 600;
  line-height: 1;
  text-decoration: none;
  transition:
    color 0.16s ease,
    background-color 0.16s ease;
}

.rg-lang__item:hover {
  color: var(--rg-ink);
  text-decoration: none;
}

.rg-lang__item.is-active {
  color: var(--rg-ink);
  background: var(--rg-hover-strong);
  box-shadow: 0 1px 2px rgb(0 0 0 / 6%);
}

.rg-icon-btn {
  display: inline-grid;
  place-items: center;
  width: 34px;
  height: 34px;
  padding: 0;
  border: 0;
  border-radius: 9px;
  background: transparent;
  color: var(--rg-muted);
  cursor: pointer;
  text-decoration: none;
  transition:
    color 0.16s ease,
    background-color 0.16s ease;
}

.rg-icon-btn:hover {
  color: var(--rg-ink);
  background: var(--rg-hover);
  text-decoration: none;
}

.rg-header__menu {
  display: none;
}

.rg-mobile-backdrop {
  position: absolute;
  top: 100%;
  right: 0;
  left: 0;
  z-index: -1;
  height: calc(100vh - 64px);
  background: rgb(12 10 9 / 28%);
  backdrop-filter: blur(2px);
}

.rg-mobile-nav {
  position: absolute;
  top: 100%;
  right: 0;
  left: 0;
  max-height: calc(100vh - 64px);
  max-height: calc(100dvh - 64px);
  padding: 10px 16px 18px;
  overflow-y: auto;
  border-bottom: 1px solid var(--rg-line);
  background: var(--rg-surface);
  box-shadow: 0 24px 48px -24px rgb(0 0 0 / 30%);
}

.rg-mobile-nav__links {
  display: flex;
  flex-direction: column;
}

.rg-mobile-nav__links a {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 13px 8px;
  border-bottom: 1px solid var(--rg-line-soft);
  color: var(--rg-ink);
  font-size: 16px;
  font-weight: 600;
  text-decoration: none;
}

.rg-mobile-nav__links a :deep(.rg-icon) {
  color: var(--rg-faint);
}

.rg-mobile-nav__foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 16px 8px 0;
  color: var(--rg-muted);
  font-family: var(--rg-font-mono);
  font-size: 11.5px;
}

.rg-mobile-nav__foot a {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  color: var(--rg-ink);
  font-family: var(--rg-font-sans);
  font-size: 13px;
  font-weight: 600;
  text-decoration: none;
}

.rg-mobile-nav-enter-active,
.rg-mobile-nav-leave-active {
  transition:
    opacity 0.16s ease,
    transform 0.16s ease;
}

.rg-mobile-nav-enter-from,
.rg-mobile-nav-leave-to {
  opacity: 0;
  transform: translateY(-8px);
}

@media (max-width: 940px) {
  .rg-header__inner {
    gap: 12px;
  }

  .rg-nav {
    display: none;
  }

  .rg-header__menu {
    display: inline-grid;
  }

  .rg-header__github {
    display: none;
  }

  .rg-brand__version {
    display: none;
  }
}

@media (max-width: 420px) {
  .rg-header__inner {
    padding: 0 16px;
  }

  .rg-header__actions {
    gap: 2px;
  }

  .rg-lang {
    margin-right: 0;
  }

  .rg-lang__item {
    padding: 0 6px;
  }
}

@media (prefers-reduced-motion: reduce) {
  .rg-nav__link,
  .rg-lang__item,
  .rg-icon-btn,
  .rg-mobile-nav-enter-active,
  .rg-mobile-nav-leave-active {
    transition: none;
  }
}
</style>
