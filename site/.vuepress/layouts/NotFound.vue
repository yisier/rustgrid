<script setup lang="ts">
import { ref } from 'vue'
import { RouteLink, useRoute, withBase } from 'vuepress/client'
import SiteHeader from '../components/SiteHeader.vue'
import RgIcon from '../components/RgIcon.vue'

const route = useRoute()
const zh = route.path === '/zh' || route.path.startsWith('/zh/')
const menuOpen = ref(false)
</script>

<template>
  <div class="rg-site">
    <SiteHeader
      :is-home="true"
      :menu-open="menuOpen"
      @toggle-menu="menuOpen = !menuOpen"
      @close-menu="menuOpen = false"
    />
    <main class="rg-notfound">
      <div class="rg-notfound__bg" aria-hidden="true" />
      <div class="rg-notfound__inner">
        <p class="rg-eyebrow">ERROR / 404</p>
        <p class="rg-notfound__code">404</p>
        <h1>{{ zh ? '这个页面不存在。' : 'This page could not be found.' }}</h1>
        <p class="rg-notfound__desc">
          {{
            zh
              ? '链接可能已经变更，或者页面被移到了别处。回到首页，或者从安装指南重新开始。'
              : 'The link may have changed, or the page moved somewhere else. Head back home, or start again from the installation guide.'
          }}
        </p>
        <div class="rg-notfound__actions">
          <RouteLink class="rg-btn rg-btn--primary" :to="zh ? '/zh/' : '/'">
            {{ zh ? '返回首页' : 'Back to home' }}
            <RgIcon name="arrow-right" :size="16" />
          </RouteLink>
          <RouteLink class="rg-btn rg-btn--secondary" :to="zh ? '/zh/guide/install.html' : '/guide/install.html'">
            {{ zh ? '安装指南' : 'Installation guide' }}
          </RouteLink>
        </div>
        <a class="rg-notfound__gh" :href="withBase(zh ? '/zh/' : '/') + '#guides'">
          {{ zh ? '浏览全部文档' : 'Browse all documentation' }} &rarr;
        </a>
      </div>
    </main>
  </div>
</template>

<style scoped>
.rg-notfound {
  position: relative;
  display: grid;
  place-items: center;
  min-height: calc(100vh - 64px);
  overflow: hidden;
  background: var(--rg-bg);
}

.rg-notfound__bg {
  position: absolute;
  inset: 0;
  background-image:
    linear-gradient(var(--rg-grid-line) 1px, transparent 1px),
    linear-gradient(90deg, var(--rg-grid-line) 1px, transparent 1px);
  background-size: 56px 56px;
  -webkit-mask-image: radial-gradient(ellipse 70% 70% at 50% 45%, #000 20%, transparent 75%);
  mask-image: radial-gradient(ellipse 70% 70% at 50% 45%, #000 20%, transparent 75%);
}

.rg-notfound__inner {
  position: relative;
  z-index: 1;
  width: 100%;
  max-width: 620px;
  padding: 56px 24px;
  text-align: center;
}

.rg-notfound__code {
  margin: 8px 0 0;
  color: var(--rg-ink);
  font-family: var(--rg-font-mono);
  font-size: clamp(5rem, 15vw, 9rem);
  font-weight: 700;
  letter-spacing: -0.07em;
  line-height: 1;
}

.rg-notfound h1 {
  margin: 14px 0 0;
  color: var(--rg-ink);
  font-size: clamp(1.6rem, 3vw, 2.2rem);
  font-weight: 720;
  letter-spacing: -0.035em;
}

.rg-notfound__desc {
  max-width: 460px;
  margin: 14px auto 0;
  color: var(--rg-muted);
  font-size: 14px;
  line-height: 1.75;
}

.rg-notfound__actions {
  display: flex;
  flex-wrap: wrap;
  justify-content: center;
  gap: 10px;
  margin-top: 28px;
}

.rg-notfound__gh {
  display: inline-block;
  margin-top: 22px;
  color: var(--rg-accent-text);
  font-size: 12.5px;
  font-weight: 600;
  text-decoration: none;
}

.rg-notfound__gh:hover {
  text-decoration: underline;
  text-underline-offset: 3px;
}
</style>
