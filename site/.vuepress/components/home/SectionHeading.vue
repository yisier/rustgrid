<script setup lang="ts">
defineProps<{
  eyebrow: string
  title: string
  description?: string
}>()
</script>

<template>
  <header class="rg-section-head">
    <div class="rg-section-head__lead">
      <p class="rg-eyebrow">{{ eyebrow }}</p>
      <h2 class="rg-section-head__title">{{ title }}</h2>
    </div>
    <div v-if="description || $slots.default" class="rg-section-head__side">
      <p v-if="description" class="rg-section-head__desc">{{ description }}</p>
      <slot />
    </div>
  </header>
</template>
