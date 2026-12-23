<script setup lang="ts">
import ThemeLayout from '@vuepress/theme-default/layouts/Layout.vue'
import { computed } from 'vue'
import { usePageData } from 'vuepress/client'
import AdSlot from '../components/AdSlot.vue'
import HomeLayout from './HomeLayout.vue'

const page = usePageData()
const isHome = computed(() => page.value.frontmatter?.home === true)
</script>

<template>
  <ThemeLayout>
    <template v-if="isHome" #page>
      <HomeLayout />
    </template>
    <template #page-content-bottom>
      <AdSlot slot="doc-bottom" />
    </template>
  </ThemeLayout>
</template>
