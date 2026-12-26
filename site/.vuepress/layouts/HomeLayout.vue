<script setup>
import { nextTick, onMounted } from 'vue'
import AdSlot from '../components/AdSlot.vue'
import SiteFooter from '../components/SiteFooter.vue'
import HomeHero from '../components/home/HomeHero.vue'
import HomeFeatures from '../components/home/HomeFeatures.vue'
import HomeShowcase from '../components/home/HomeShowcase.vue'
import HomeGuides from '../components/home/HomeGuides.vue'
import HomeCta from '../components/home/HomeCta.vue'
import BenchReport from '../components/BenchReport.vue'

/** Landing on /#benchmark (or /zh/#download) should keep the section title clear of the header. */
onMounted(() => {
  const alignHash = () => {
    const raw = window.location.hash
    if (!raw) return
    let id = raw.slice(1)
    try {
      id = decodeURIComponent(id)
    } catch {
      /* keep the raw fragment */
    }
    const target = document.getElementById(id)
    if (!target) return
    const top = Math.max(0, Math.round(target.getBoundingClientRect().top + window.scrollY - 64))
    if (Math.abs(window.scrollY - top) > 2) window.scrollTo({ top, behavior: 'auto' })
  }
  nextTick(() => {
    alignHash()
    window.requestAnimationFrame(() => {
      alignHash()
      window.setTimeout(alignHash, 140)
    })
  })
})
</script>

<template>
  <main class="rg-home">
    <HomeHero />
    <HomeFeatures />
    <HomeShowcase />
    <BenchReport />
    <HomeGuides />
    <div class="rg-home__ad rg-container">
      <AdSlot slot="home" />
    </div>
    <HomeCta />
    <SiteFooter />
  </main>
</template>

<style scoped>
.rg-home {
  min-height: 100vh;
  background: var(--rg-bg);
}

.rg-home__ad {
  padding-bottom: 8px;
}
</style>
