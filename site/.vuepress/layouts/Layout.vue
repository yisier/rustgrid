<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { usePageData, usePageFrontmatter } from 'vuepress/client'
import SiteHeader from '../components/SiteHeader.vue'
import DocsLayout from './DocsLayout.vue'
import HomeLayout from './HomeLayout.vue'

const page = usePageData()
const frontmatter = usePageFrontmatter()

const isHome = computed(() => frontmatter.value.home === true)
const homeMenuOpen = ref(false)
const docsSidebarOpen = ref(false)

const menuOpen = computed(() => (isHome.value ? homeMenuOpen.value : docsSidebarOpen.value))

function toggleMenu(): void {
  if (isHome.value) homeMenuOpen.value = !homeMenuOpen.value
  else docsSidebarOpen.value = !docsSidebarOpen.value
}

function closeMenus(): void {
  homeMenuOpen.value = false
  docsSidebarOpen.value = false
}

watch(
  () => page.value.path,
  () => closeMenus(),
)
</script>

<template>
  <div class="rg-site">
    <SiteHeader
      :is-home="isHome"
      :menu-open="menuOpen"
      @toggle-menu="toggleMenu"
      @close-menu="closeMenus"
    />
    <HomeLayout v-if="isHome" />
    <DocsLayout v-else :sidebar-open="docsSidebarOpen" @close-sidebar="closeMenus" />
  </div>
</template>
