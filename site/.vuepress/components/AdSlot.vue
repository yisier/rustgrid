<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { usePageFrontmatter, useRoute, withBase } from 'vuepress/client'
import {
  adSlots,
  campaigns,
  type AdCampaign,
  type AdLocale,
  type AdSlotId,
} from '../data/ads'

const props = defineProps<{ slot: AdSlotId }>()

const route = useRoute()
const frontmatter = usePageFrontmatter()

const locale = computed<AdLocale>(() =>
  route.path === '/zh' || route.path.startsWith('/zh/') ? 'zh' : 'en',
)

function today(): string {
  const now = new Date()
  const month = String(now.getMonth() + 1).padStart(2, '0')
  const day = String(now.getDate()).padStart(2, '0')
  return `${now.getFullYear()}-${month}-${day}`
}

function isSafeUrl(url: string): boolean {
  return /^https:\/\//i.test(url) || url.startsWith('/')
}

const candidates = computed<AdCampaign[]>(() => {
  if (!adSlots[props.slot]?.enabled) return []
  if (frontmatter.value.ads === false) return []
  const date = today()
  return campaigns.filter((campaign) => {
    if (campaign.devOnly && !import.meta.env.DEV) return false
    if (!campaign.slots.includes(props.slot)) return false
    if (!isSafeUrl(campaign.url)) return false
    const locales = campaign.locales ?? ['en', 'zh']
    if (!locales.includes(locale.value)) return false
    const copy = campaign[locale.value]
    if (!copy || (!copy.title && !copy.text)) return false
    if (campaign.start && date < campaign.start) return false
    if (campaign.end && date > campaign.end) return false
    return true
  })
})

/** Deterministic weighted pick so the server HTML and the hydrated app agree. */
function pickWeighted(list: AdCampaign[], seed: string): AdCampaign | undefined {
  if (list.length === 0) return undefined
  const weights = list.map((campaign) => Math.max(1, campaign.weight ?? 1))
  const total = weights.reduce((sum, weight) => sum + weight, 0)
  let hash = 2166136261
  for (let i = 0; i < seed.length; i += 1) {
    hash ^= seed.charCodeAt(i)
    hash = Math.imul(hash, 16777619)
  }
  let target = (hash >>> 0) % total
  for (let i = 0; i < list.length; i += 1) {
    target -= weights[i]
    if (target < 0) return list[i]
  }
  return list[list.length - 1]
}

const rotatedId = ref<string>()

const campaign = computed<AdCampaign | undefined>(() => {
  const list = candidates.value
  if (list.length === 0) return undefined
  if (rotatedId.value) {
    const rotated = list.find((item) => item.id === rotatedId.value)
    if (rotated) return rotated
  }
  return pickWeighted(list, `${route.path}|${props.slot}`)
})

/** Walk to the next campaign whenever a page is entered, remembering the last one per slot. */
function rotate(): void {
  const list = candidates.value
  if (list.length <= 1) {
    rotatedId.value = undefined
    return
  }
  const storageKey = `rg-ad-${props.slot}`
  let last = ''
  try {
    last = window.sessionStorage.getItem(storageKey) ?? ''
  } catch {
    /* storage unavailable */
  }
  const lastIndex = list.findIndex((item) => item.id === last)
  const next = list[(lastIndex + 1) % list.length]
  rotatedId.value = next.id
  try {
    window.sessionStorage.setItem(storageKey, next.id)
  } catch {
    /* storage unavailable */
  }
}

onMounted(rotate)

watch(
  () => route.path,
  () => {
    rotatedId.value = undefined
    rotate()
  },
)

const copy = computed(() => campaign.value?.[locale.value])

const label = computed(() => (locale.value === 'zh' ? '赞助' : 'Sponsored'))

const mark = computed(() => campaign.value?.sponsor.trim().charAt(0).toUpperCase() ?? '')

const imageSrc = computed(() => {
  const image = campaign.value?.image
  if (!image) return undefined
  if (/^https?:\/\//i.test(image)) return image
  return withBase(image)
})

const external = computed(() => /^https:\/\//i.test(campaign.value?.url ?? ''))
</script>

<template>
  <aside
    v-if="campaign && copy"
    class="rg-ad"
    :class="`rg-ad--${slot}`"
    :aria-label="label"
  >
    <div class="rg-ad-inner">
      <p class="rg-ad-label">{{ label }}</p>
      <a
        class="rg-ad-link no-external-link-icon"
        :href="campaign.url"
        :target="external ? '_blank' : undefined"
        :rel="external ? 'sponsored noopener noreferrer' : 'sponsored'"
        :data-ad-id="campaign.id"
        :data-ad-slot="slot"
      >
        <img
          v-if="imageSrc"
          class="rg-ad-image"
          :src="imageSrc"
          :alt="campaign.sponsor"
          loading="lazy"
          decoding="async"
        />
        <span v-else class="rg-ad-mark" aria-hidden="true">{{ mark }}</span>
        <span class="rg-ad-body">
          <span class="rg-ad-sponsor">{{ campaign.sponsor }}</span>
          <span class="rg-ad-title">{{ copy.title }}</span>
          <span class="rg-ad-text">{{ copy.text }}</span>
        </span>
        <span class="rg-ad-cta">{{ copy.cta }}<span aria-hidden="true"> →</span></span>
      </a>
    </div>
  </aside>
</template>
