<script setup>
import { Content } from 'vuepress/client'
import VPHomeFooter from '@vuepress/theme-default/components/VPHomeFooter.vue'
import VPHomeFeatures from '@vuepress/theme-default/components/VPHomeFeatures.vue'
import VPHomeHero from '@vuepress/theme-default/components/VPHomeHero.vue'
import DownloadMenu from '../components/DownloadMenu.vue'
</script>

<template>
  <main class="vp-home">
    <VPHomeHero />
    <DownloadMenu />
    <VPHomeFeatures />
    <div vp-content>
      <Content />
    </div>
    <VPHomeFooter />
  </main>
</template>
