<script setup lang="ts">
import { computed } from 'vue'
import { useRoute } from 'vuepress/client'
import DownloadMenu from '../DownloadMenu.vue'
import RgIcon from '../RgIcon.vue'
import releases from '../../data/releases.json'

const route = useRoute()
const zh = computed(() => route.path === '/zh' || route.path.startsWith('/zh/'))
const repoUrl = 'https://github.com/yisier/rustgrid'
const version = releases.version
</script>

<template>
  <section id="download" class="rg-cta-section" aria-labelledby="cta-title">
    <div class="rg-container">
      <div class="rg-cta">
        <div class="rg-cta__deco" aria-hidden="true" />
        <div class="rg-cta__copy">
          <p class="rg-eyebrow">05 / GET STARTED</p>
          <h2 id="cta-title" class="rg-cta__title">
            <template v-if="zh">把 RustGrid<br />放进你的工具箱。</template>
            <template v-else>Put RustGrid in your<br />toolkit.</template>
          </h2>
          <p class="rg-cta__desc">
            {{
              zh
                ? '一个可执行文件，约 10 MB。解压即用，不改动系统环境，也不需要安装任何运行时。'
                : 'One executable, about 10 MB. Unpack it and go — no system changes, no runtime to install.'
            }}
          </p>
        </div>

        <div class="rg-cta__actions">
          <DownloadMenu />
          <a class="rg-btn rg-btn--secondary rg-btn--lg rg-cta__github" :href="repoUrl" target="_blank" rel="noopener noreferrer">
            <RgIcon name="github" :size="17" />
            {{ zh ? '在 GitHub 查看源码' : 'View source on GitHub' }}
          </a>
          <p class="rg-cta__meta">
            v{{ version }} · Apache-2.0 · Windows / macOS / Linux
          </p>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped>
.rg-cta-section {
  padding: 8px 0 96px;
  background: var(--rg-bg);
  scroll-margin-top: 64px;
}

.rg-cta {
  position: relative;
  display: grid;
  grid-template-columns: minmax(0, 1.08fr) minmax(0, 0.92fr);
  gap: 48px;
  align-items: center;
  padding: 52px 54px;
  border: 1px solid var(--rg-line);
  border-radius: 24px;
  background:
    radial-gradient(60% 120% at 100% 100%, var(--rg-accent-soft), transparent 62%),
    linear-gradient(var(--rg-grid-line) 1px, transparent 1px) 0 0 / 100% 48px,
    linear-gradient(90deg, var(--rg-grid-line) 1px, transparent 1px) 0 0 / 48px 100%,
    var(--rg-surface);
  box-shadow: var(--rg-shadow-sm);
}

/* Keeps the decorative ring clipped to the card without clipping the download menu. */
.rg-cta__deco {
  position: absolute;
  inset: 0;
  overflow: hidden;
  border-radius: inherit;
  pointer-events: none;
}

.rg-cta__deco::after {
  content: '';
  position: absolute;
  right: -90px;
  bottom: -130px;
  width: 360px;
  height: 360px;
  border: 1px solid var(--rg-accent-line);
  border-radius: 50%;
}

.rg-cta__copy,
.rg-cta__actions {
  position: relative;
  z-index: 2;
}

.rg-cta__title {
  max-width: 580px;
  margin: 0;
  padding-bottom: 0;
  border-bottom: 0;
  color: var(--rg-ink);
  font-size: clamp(1.9rem, 3.3vw, 2.85rem);
  font-weight: 740;
  letter-spacing: -0.04em;
  line-height: 1.14;
  text-wrap: balance;
}

.rg-cta__desc {
  max-width: 470px;
  margin: 18px 0 0;
  color: var(--rg-muted);
  font-size: 14.5px;
  line-height: 1.75;
}

.rg-cta__actions {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 10px;
}

.rg-cta__github {
  width: 100%;
  max-width: 348px;
}

.rg-cta__meta {
  margin: 4px 0 0;
  color: var(--rg-faint);
  font-family: var(--rg-font-mono);
  font-size: 10px;
  letter-spacing: 0.02em;
}

@media (max-width: 920px) {
  .rg-cta {
    grid-template-columns: minmax(0, 1fr);
    gap: 30px;
    padding: 38px 32px;
  }
}

@media (max-width: 660px) {
  .rg-cta-section {
    padding-bottom: 64px;
  }

  .rg-cta {
    padding: 28px 20px;
    border-radius: 18px;
  }

  .rg-cta__actions,
  .rg-cta__actions :deep(.rg-download),
  .rg-cta__github {
    width: 100%;
    max-width: 100%;
  }
}
</style>
