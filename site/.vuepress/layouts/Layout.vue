<script setup lang="ts">
import ThemeLayout from '@vuepress/theme-default/layouts/Layout.vue'
import AdSlot from '../components/AdSlot.vue'
</script>

<template>
  <ThemeLayout>
    <template #page-content-bottom>
      <AdSlot slot="doc-bottom" />
    </template>
  </ThemeLayout>
</template>
