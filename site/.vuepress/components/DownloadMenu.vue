<script setup>
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { usePageData, withBase } from 'vuepress/client'
import {
  DEFAULT_PLATFORM,
  PLATFORM_ORDER,
  assetForPlatform,
  detectPlatform,
  platformDownloadUrl,
} from '../data/downloads'

const page = usePageData()
const zh = computed(() => page.value.path.startsWith('/zh/'))
const t = (en, cn) => (zh.value ? cn : en)
const source = computed(() => (zh.value ? 'cnb' : 'github'))

const PLATFORM_LABELS = {
  'windows-x64': { en: 'Windows 10/11 (x64)', zh: 'Windows 10/11（x64）' },
  'windows-arm64': { en: 'Windows 11 (ARM64)', zh: 'Windows 11（ARM64）' },
  'macos-arm64': { en: 'macOS (Apple Silicon)', zh: 'macOS（Apple Silicon）' },
  'macos-x64': { en: 'macOS (Intel)', zh: 'macOS（Intel）' },
  'linux-x64': { en: 'Linux x64', zh: 'Linux x64' },
  'linux-arm64': { en: 'Linux ARM64', zh: 'Linux ARM64' },
}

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
  const labels = PLATFORM_LABELS[platform]
  return labels ? (zh.value ? labels.zh : labels.en) : platform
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
  <div id="download" ref="root" class="rg-download">
    <div class="rg-download__bar">
      <a class="rg-download__main" :href="mainUrl">
        <span class="rg-download__logo">
          <img :src="logoUrl" alt="" />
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
              stroke-width="2"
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
  align-items: center;
  margin: 0 auto 2.75rem;
  width: 100%;
}

.rg-download__bar {
  display: flex;
  align-items: stretch;
  width: min(100%, 460px);
  border: 1px solid var(--vp-c-border);
  border-radius: 26px;
  background: var(--vp-c-bg-alt);
  box-shadow: 0 10px 30px rgb(15 23 42 / 12%);
  overflow: hidden;
  transition:
    border-color 0.2s ease,
    box-shadow 0.2s ease;
}

.rg-download__bar:hover {
  border-color: var(--vp-c-accent);
  box-shadow: 0 12px 32px rgb(37 99 235 / 16%);
}

.rg-download__main {
  display: flex;
  align-items: center;
  gap: 0.85rem;
  flex: 1;
  min-width: 0;
  padding: 0.75rem 1.1rem 0.75rem 0.85rem;
  color: var(--vp-c-text-1);
  text-decoration: none;
}

.rg-download__main:hover {
  color: var(--vp-c-text-1);
  text-decoration: none;
  background: var(--vp-c-accent-soft);
}

.rg-download__logo {
  display: grid;
  place-items: center;
  width: 46px;
  height: 46px;
  flex: none;
  border-radius: 13px;
  background: linear-gradient(145deg, #dbeafe, #eff6ff);
  border: 1px solid rgb(37 99 235 / 15%);
}

html.dark .rg-download__logo {
  background: linear-gradient(145deg, #1e3a8a, #172554);
  border-color: rgb(96 165 250 / 25%);
}

.rg-download__logo img {
  display: block;
  width: 32px;
  height: 32px;
  margin: 0;
  border: 0;
  border-radius: 0;
  box-shadow: none;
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
  font-size: 1.12rem;
  font-weight: 700;
  letter-spacing: -0.01em;
  color: var(--vp-c-text-1);
}

.rg-download__subtitle {
  margin-top: 0.22rem;
  font-size: 0.8rem;
  color: var(--vp-c-text-2);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  max-width: 100%;
}

.rg-download__toggle {
  display: grid;
  place-items: center;
  width: 58px;
  flex: none;
  border: 0;
  border-left: 1px solid var(--vp-c-border);
  background: transparent;
  color: var(--vp-c-text-2);
  cursor: pointer;
  transition:
    background-color 0.15s ease,
    color 0.15s ease;
}

.rg-download__toggle:hover {
  background: var(--vp-c-accent-soft);
  color: var(--vp-c-accent);
}

.rg-download__toggle:focus-visible {
  outline: 2px solid var(--vp-c-accent);
  outline-offset: -3px;
}

.rg-download__chevron {
  width: 20px;
  height: 20px;
  transition: transform 0.2s ease;
}

.rg-download__chevron.is-open {
  transform: rotate(180deg);
}

.rg-download__menu {
  display: flex;
  flex-direction: column;
  gap: 2px;
  width: min(100%, 470px);
  margin-top: 0.65rem;
  padding: 0.45rem;
  border: 1px solid var(--vp-c-border);
  border-radius: 18px;
  background: var(--vp-c-bg-alt);
  box-shadow: 0 18px 46px rgb(15 23 42 / 20%);
  text-align: left;
}

html.dark .rg-download__menu {
  background: #18181b;
  box-shadow: 0 18px 46px rgb(0 0 0 / 45%);
}

.rg-download__item {
  display: grid;
  grid-template-columns: 38px minmax(0, 1fr) 26px;
  align-items: center;
  gap: 0.75rem;
  padding: 0.62rem 0.7rem;
  border-radius: 12px;
  color: var(--vp-c-text-1);
  text-decoration: none;
  transition: background-color 0.15s ease;
}

.rg-download__item:hover {
  background: var(--vp-c-accent-soft);
  color: var(--vp-c-text-1);
  text-decoration: none;
}

.rg-download__item:focus-visible {
  outline: 2px solid var(--vp-c-accent);
  outline-offset: -2px;
}

.rg-download__os {
  display: grid;
  place-items: center;
  width: 34px;
  height: 34px;
  color: var(--vp-c-text-1);
}

.rg-download__os svg {
  display: block;
  width: 26px;
  height: 26px;
}

.rg-download__item-copy {
  display: flex;
  flex-direction: column;
  min-width: 0;
  line-height: 1.3;
}

.rg-download__item-title {
  font-size: 0.92rem;
  font-weight: 600;
  color: var(--vp-c-text-1);
}

.rg-download__item-meta {
  margin-top: 0.12rem;
  font-size: 0.73rem;
  color: var(--vp-c-text-mute);
  font-variant-numeric: tabular-nums;
}

.rg-download__action {
  display: grid;
  place-items: center;
  color: var(--vp-c-text-mute);
  transition: color 0.15s ease;
}

.rg-download__action svg {
  width: 20px;
  height: 20px;
}

.rg-download__item:hover .rg-download__action {
  color: var(--vp-c-accent);
}

.rg-download-pop-enter-active,
.rg-download-pop-leave-active {
  transition:
    opacity 0.16s ease,
    transform 0.16s ease;
}

.rg-download-pop-enter-from,
.rg-download-pop-leave-to {
  opacity: 0;
  transform: translateY(-6px) scale(0.98);
}

@media (max-width: 520px) {
  .rg-download__bar {
    border-radius: 22px;
  }

  .rg-download__title {
    font-size: 1rem;
  }

  .rg-download__toggle {
    width: 50px;
  }
}

@media (prefers-reduced-motion: reduce) {
  .rg-download__bar,
  .rg-download__chevron,
  .rg-download__menu,
  .rg-download__item,
  .rg-download__action,
  .rg-download-pop-enter-active,
  .rg-download-pop-leave-active {
    transition: none;
  }
}
</style>
