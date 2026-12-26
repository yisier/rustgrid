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
        <span class="rg-ad-cta">{{ copy.cta }} <span aria-hidden="true">&rarr;</span></span>
      </a>
    </div>
  </aside>
</template>

<style scoped>
.rg-ad {
  margin: 0;
}

.rg-ad--doc-top {
  margin: 26px 0 30px;
}

.rg-ad--doc-bottom {
  margin: 44px 0 8px;
}

.rg-ad-inner {
  overflow: hidden;
  border: 1px solid var(--rg-line);
  border-radius: 14px;
  background:
    radial-gradient(90% 130% at 0% 0%, var(--rg-accent-soft), transparent 58%),
    var(--rg-surface);
  transition:
    border-color 0.18s ease,
    box-shadow 0.18s ease;
}

.rg-ad-inner:hover {
  border-color: var(--rg-line-strong);
  box-shadow: var(--rg-shadow-sm);
}

.rg-ad-label {
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 0;
  padding: 11px 16px 0;
  color: var(--rg-muted);
  font-family: var(--rg-font-mono);
  font-size: 10px;
  font-weight: 600;
  letter-spacing: 0.09em;
  line-height: 1.2;
  text-transform: uppercase;
}

.rg-ad-label::before {
  content: '';
  width: 5px;
  height: 5px;
  border-radius: 50%;
  background: var(--rg-accent);
}

.rg-ad-link {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  align-items: center;
  gap: 14px;
  padding: 9px 16px 14px;
  color: var(--rg-ink);
  text-decoration: none;
}

.rg-ad-link:hover {
  color: var(--rg-ink);
  text-decoration: none;
}

.rg-ad-mark {
  display: grid;
  place-items: center;
  width: 44px;
  height: 44px;
  border-radius: 11px;
  background: linear-gradient(135deg, var(--rg-accent), #f59e0b);
  color: #fff;
  font-size: 18px;
  font-weight: 700;
}

.rg-ad-image {
  display: block;
  box-sizing: content-box;
  width: 90px;
  height: 38px;
  padding: 5px 8px;
  border: 1px solid var(--rg-line);
  border-radius: 10px;
  background: #fff;
  object-fit: contain;
  box-shadow: none;
}

.rg-ad-body {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
  line-height: 1.45;
}

.rg-ad-sponsor {
  color: var(--rg-accent-text);
  font-family: var(--rg-font-mono);
  font-size: 10px;
  font-weight: 600;
  letter-spacing: 0.06em;
  text-transform: uppercase;
}

.rg-ad-title {
  color: var(--rg-ink);
  font-size: 13.5px;
  font-weight: 650;
  letter-spacing: -0.01em;
}

.rg-ad-text {
  color: var(--rg-muted);
  font-size: 12px;
  line-height: 1.55;
}

.rg-ad-cta {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 6px 12px;
  border-radius: 8px;
  background: var(--rg-accent-soft);
  color: var(--rg-accent-text);
  font-size: 12px;
  font-weight: 650;
  line-height: 1.4;
  white-space: nowrap;
  transition:
    background-color 0.16s ease,
    color 0.16s ease;
}

.rg-ad-link:hover .rg-ad-cta {
  background: var(--rg-accent);
  color: #fff;
}

/* Home: a wider, calmer strip between the guide cards and the closing CTA. */
.rg-ad--home .rg-ad-inner {
  border-radius: 16px;
}

.rg-ad--home .rg-ad-label {
  padding: 15px 22px 0;
}

.rg-ad--home .rg-ad-link {
  gap: 18px;
  padding: 10px 22px 18px;
}

.rg-ad--home .rg-ad-image {
  width: 132px;
  height: 52px;
  padding: 7px 12px;
  border-radius: 11px;
}

.rg-ad--home .rg-ad-mark {
  width: 56px;
  height: 56px;
  border-radius: 12px;
  font-size: 22px;
}

.rg-ad--home .rg-ad-title {
  font-size: 15.5px;
}

.rg-ad--home .rg-ad-text {
  font-size: 12.5px;
}

.rg-ad--home .rg-ad-cta {
  padding: 8px 14px;
  font-size: 12.5px;
}

@media (max-width: 640px) {
  .rg-ad-link,
  .rg-ad--home .rg-ad-link {
    grid-template-columns: auto minmax(0, 1fr);
    row-gap: 10px;
    padding-inline: 14px;
  }

  .rg-ad-cta {
    grid-column: 2;
    justify-self: start;
  }

  .rg-ad--home .rg-ad-image {
    width: 96px;
    height: 42px;
  }
}

@media (prefers-reduced-motion: reduce) {
  .rg-ad-inner,
  .rg-ad-cta {
    transition: none;
  }
}
</style>
