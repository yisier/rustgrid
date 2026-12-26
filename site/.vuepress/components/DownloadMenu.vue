<script setup>
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { usePageData, withBase } from 'vuepress/client'
import {
  DEFAULT_PLATFORM,
  PLATFORM_ORDER,
  assetForPlatform,
  detectPlatform,
  platformDownloadUrl,
  platformLabel,
} from '../data/downloads'

const page = usePageData()
const zh = computed(() => page.value.path.startsWith('/zh/'))
const t = (en, cn) => (zh.value ? cn : en)
const source = computed(() => (zh.value ? 'cnb' : 'github'))

function osFamily(platform) {
  if (platform.startsWith('windows')) return 'windows'
  if (platform.startsWith('macos')) return 'macos'
  return 'linux'
}

function fmtMb(bytes) {
  return `${(bytes / 1_000_000).toFixed(1)} MB`
}

function assetExtension(file) {
  return file.endsWith('.zip') ? 'ZIP' : 'TAR.GZ'
}

function labelFor(platform) {
  return platformLabel(platform, zh.value)
}

const detected = ref(DEFAULT_PLATFORM)
const open = ref(false)
const root = ref(null)

const detectedLabel = computed(() => labelFor(detected.value))
const mainUrl = computed(() => platformDownloadUrl(source.value, detected.value))
const logoUrl = withBase('/images/logo.png')

const items = computed(() =>
  PLATFORM_ORDER.map((platform) => {
    const asset = assetForPlatform(platform)
    return {
      platform,
      os: osFamily(platform),
      label: labelFor(platform),
      meta: `${assetExtension(asset.file)} · ${fmtMb(asset.bytes)}`,
      url: platformDownloadUrl(source.value, platform),
    }
  }),
)

function onDocumentClick(event) {
  if (root.value && !root.value.contains(event.target)) open.value = false
}

function onKeydown(event) {
  if (event.key === 'Escape') open.value = false
}

onMounted(async () => {
  document.addEventListener('click', onDocumentClick)
  document.addEventListener('keydown', onKeydown)
  detected.value = await detectPlatform()
})

onBeforeUnmount(() => {
  document.removeEventListener('click', onDocumentClick)
  document.removeEventListener('keydown', onKeydown)
})
</script>

<template>
  <div ref="root" class="rg-download">
    <div class="rg-download__bar">
      <a class="rg-download__main" :href="mainUrl">
        <span class="rg-download__logo">
          <img :src="logoUrl" alt="" width="28" height="28" />
        </span>
        <span class="rg-download__copy">
          <span class="rg-download__title">{{ t('Download RustGrid', '下载 RustGrid') }}</span>
          <span class="rg-download__subtitle">{{ detectedLabel }}</span>
        </span>
      </a>
      <button
        type="button"
        class="rg-download__toggle"
        :aria-expanded="open"
        aria-haspopup="menu"
        :aria-label="t('Choose another platform', '选择其他平台')"
        @click="open = !open"
      >
        <svg
          class="rg-download__chevron"
          :class="{ 'is-open': open }"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="m6 9 6 6 6-6" />
        </svg>
      </button>
    </div>

    <Transition name="rg-download-pop">
      <div v-if="open" class="rg-download__menu" role="menu">
        <a
          v-for="item in items"
          :key="item.platform"
          class="rg-download__item"
          :href="item.url"
          role="menuitem"
          @click="open = false"
        >
          <span class="rg-download__os" :class="`is-${item.os}`" aria-hidden="true">
            <svg v-if="item.os === 'windows'" viewBox="0 0 24 24">
              <rect x="2" y="2" width="9" height="9" rx="1" fill="#f25022" />
              <rect x="13" y="2" width="9" height="9" rx="1" fill="#7fba00" />
              <rect x="2" y="13" width="9" height="9" rx="1" fill="#00a4ef" />
              <rect x="13" y="13" width="9" height="9" rx="1" fill="#ffb900" />
            </svg>
            <svg v-else-if="item.os === 'macos'" viewBox="0 0 24 24">
              <path
                fill="currentColor"
                d="M12.152 6.896c-.948 0-2.415-1.078-3.96-1.04-2.04.027-3.91 1.183-4.961 3.014-2.117 3.675-.546 9.103 1.519 12.09 1.013 1.454 2.208 3.09 3.792 3.039 1.52-.065 2.09-.987 3.935-.987 1.831 0 2.35.987 3.96.948 1.637-.026 2.676-1.48 3.676-2.948 1.156-1.688 1.636-3.325 1.662-3.415-.039-.013-3.182-1.221-3.22-4.857-.026-3.04 2.48-4.494 2.597-4.559-1.429-2.09-3.623-2.324-4.39-2.376-2-.156-3.675 1.09-4.61 1.09zM15.53 3.83c.843-1.012 1.4-2.427 1.245-3.83-1.207.052-2.662.805-3.532 1.818-.78.896-1.454 2.338-1.273 3.714 1.338.104 2.715-.688 3.559-1.701"
              />
            </svg>
            <svg v-else viewBox="0 0 24 24">
              <path
                fill="#27272a"
                d="M12 2.2c-2.5 0-4.2 2-4.2 4.8 0 1.6.2 2.8-.3 4.1C6.3 13.5 4.8 15.8 5 18c.2 2.2 2 3.8 4.4 3.8.8 0 1.7-.3 2.6-.3s1.8.3 2.6.3c2.4 0 4.2-1.6 4.4-3.8.2-2.2-1.3-4.5-2.5-6.9-.5-1.3-.3-2.5-.3-4.1C16.2 4.2 14.5 2.2 12 2.2z"
              />
              <ellipse cx="12" cy="16" rx="3.3" ry="4.2" fill="#fff" />
              <circle cx="10.4" cy="8.6" r=".9" fill="#fff" />
              <circle cx="13.6" cy="8.6" r=".9" fill="#fff" />
              <path fill="#f59e0b" d="M10.5 10.2h3L12 12.3z" />
            </svg>
          </span>
          <span class="rg-download__item-copy">
            <span class="rg-download__item-title">{{ item.label }}</span>
            <span class="rg-download__item-meta">{{ item.meta }}</span>
          </span>
          <span class="rg-download__action" aria-hidden="true">
            <svg
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="1.9"
              stroke-linecap="round"
              stroke-linejoin="round"
            >
              <path d="M12 3v12" />
              <path d="m7 10 5 5 5-5" />
              <path d="M5 21h14" />
            </svg>
          </span>
        </a>
      </div>
    </Transition>
  </div>
</template>

<style scoped>
.rg-download {
  position: relative;
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  width: 100%;
  max-width: 348px;
}

.rg-download__bar {
  display: flex;
  align-items: stretch;
  width: 100%;
  overflow: hidden;
  border-radius: 12px;
  background: var(--rg-accent);
  box-shadow:
    inset 0 1px 0 rgb(255 255 255 / 18%),
    0 12px 28px -14px rgb(230 80 18 / 62%);
  transition:
    background-color 0.18s ease,
    box-shadow 0.18s ease,
    transform 0.18s ease;
}

.rg-download__bar:hover {
  background: var(--rg-accent-hover);
  box-shadow:
    inset 0 1px 0 rgb(255 255 255 / 16%),
    0 16px 32px -14px rgb(230 80 18 / 68%);
  transform: translateY(-1px);
}

.rg-download__main {
  display: flex;
  flex: 1;
  align-items: center;
  gap: 11px;
  min-width: 0;
  padding: 9px 14px 9px 10px;
  color: #fff;
  text-decoration: none;
  transition: background-color 0.16s ease;
}

.rg-download__main:hover {
  background: rgb(0 0 0 / 9%);
  color: #fff;
  text-decoration: none;
}

.rg-download__logo {
  display: grid;
  flex: none;
  place-items: center;
  width: 36px;
  height: 36px;
  border-radius: 9px;
  background: #fff;
  box-shadow: 0 1px 3px rgb(0 0 0 / 14%);
}

.rg-download__logo img {
  display: block;
  width: 28px;
  height: 28px;
  border-radius: 5px;
}

.rg-download__copy {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  min-width: 0;
  line-height: 1.25;
  text-align: left;
}

.rg-download__title {
  color: #fff;
  font-size: 14.5px;
  font-weight: 690;
  letter-spacing: -0.01em;
}

.rg-download__subtitle {
  max-width: 100%;
  margin-top: 2px;
  overflow: hidden;
  color: rgb(255 255 255 / 82%);
  font-size: 11.5px;
  font-weight: 500;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.rg-download__toggle {
  display: grid;
  flex: none;
  place-items: center;
  width: 46px;
  padding: 0;
  border: 0;
  border-left: 1px solid rgb(255 255 255 / 24%);
  background: transparent;
  color: #fff;
  cursor: pointer;
  transition: background-color 0.16s ease;
}

.rg-download__toggle:hover {
  background: rgb(0 0 0 / 10%);
}

.rg-download__toggle:focus-visible {
  outline: 2px solid #fff;
  outline-offset: -4px;
}

.rg-download__chevron {
  width: 18px;
  height: 18px;
  transition: transform 0.2s ease;
}

.rg-download__chevron.is-open {
  transform: rotate(180deg);
}

.rg-download__menu {
  position: absolute;
  top: calc(100% + 8px);
  left: 0;
  z-index: 45;
  display: flex;
  flex-direction: column;
  gap: 2px;
  width: min(360px, calc(100vw - 32px));
  padding: 6px;
  border: 1px solid var(--rg-line);
  border-radius: 14px;
  background: var(--rg-surface);
  box-shadow: var(--rg-shadow-lg);
  text-align: left;
}

.rg-download__item {
  display: grid;
  grid-template-columns: 32px minmax(0, 1fr) 24px;
  align-items: center;
  gap: 10px;
  padding: 8px 9px;
  border-radius: 9px;
  color: var(--rg-ink);
  text-decoration: none;
  transition: background-color 0.14s ease;
}

.rg-download__item:hover {
  background: var(--rg-hover);
  color: var(--rg-ink);
  text-decoration: none;
}

.rg-download__item:focus-visible {
  outline: 2px solid var(--rg-accent);
  outline-offset: -2px;
}

.rg-download__os {
  display: grid;
  place-items: center;
  width: 30px;
  height: 30px;
  border-radius: 7px;
  background: var(--rg-bg-alt);
  color: var(--rg-ink);
}

.rg-download__os svg {
  display: block;
  width: 20px;
  height: 20px;
}

.rg-download__os.is-macos {
  color: var(--rg-ink);
}

.rg-download__item-copy {
  display: flex;
  flex-direction: column;
  min-width: 0;
  line-height: 1.3;
}

.rg-download__item-title {
  color: var(--rg-ink);
  font-size: 13px;
  font-weight: 600;
}

.rg-download__item-meta {
  margin-top: 1px;
  color: var(--rg-muted);
  font-family: var(--rg-font-mono);
  font-size: 10.5px;
  font-variant-numeric: tabular-nums;
}

.rg-download__action {
  display: grid;
  place-items: center;
  color: var(--rg-faint);
  transition: color 0.14s ease;
}

.rg-download__action svg {
  width: 17px;
  height: 17px;
}

.rg-download__item:hover .rg-download__action {
  color: var(--rg-accent-text);
}

.rg-download-pop-enter-active,
.rg-download-pop-leave-active {
  transition:
    opacity 0.15s ease,
    transform 0.15s ease;
}

.rg-download-pop-enter-from,
.rg-download-pop-leave-to {
  opacity: 0;
  transform: translateY(-5px) scale(0.985);
}

@media (max-width: 420px) {
  .rg-download {
    max-width: 100%;
  }
}

@media (prefers-reduced-motion: reduce) {
  .rg-download__bar,
  .rg-download__main,
  .rg-download__toggle,
  .rg-download__chevron,
  .rg-download__item,
  .rg-download__action,
  .rg-download-pop-enter-active,
  .rg-download-pop-leave-active {
    transition: none;
  }
}
</style>
