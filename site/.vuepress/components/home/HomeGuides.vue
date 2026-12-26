<script setup lang="ts">
import { computed } from 'vue'
import { RouteLink, useRoute, withBase } from 'vuepress/client'
import RgIcon from '../RgIcon.vue'
import SectionHeading from './SectionHeading.vue'
import {
  GUIDE_CARD_DESCRIPTIONS,
  GUIDE_GROUPS,
  type Locale,
} from '../../data/navigation'

const route = useRoute()
const zh = computed(() => route.path === '/zh' || route.path.startsWith('/zh/'))
const locale = computed<Locale>(() => (zh.value ? 'zh' : 'en'))
const groups = computed(() => GUIDE_GROUPS[locale.value])
const descriptions = computed(() => GUIDE_CARD_DESCRIPTIONS[locale.value])
const totalDocs = computed(() => groups.value.reduce((sum, group) => sum + group.items.length, 0))
const issuesUrl = 'https://github.com/yisier/rustgrid/issues'

const heading = computed(() => ({
  eyebrow: '04 / DOCUMENTATION',
  title: zh.value ? '从安装到进阶，按步骤上手。' : 'From install to advanced, one step at a time.',
  description: zh.value
    ? `${totalDocs.value} 篇短文档覆盖每个模块：怎么连数据库、怎么改表、怎么写查询，以及出问题时去哪里找答案。`
    : `${totalDocs.value} focused articles cover every module: how to connect, edit tables, write queries and find the answer when something looks different.`,
}))
</script>

<template>
  <section id="guides" class="rg-guides">
    <div class="rg-container">
      <SectionHeading :eyebrow="heading.eyebrow" :title="heading.title" :description="heading.description" />

      <div class="rg-guides__grid">
        <article v-for="(group, index) in groups" :key="group.id" class="rg-guide-card">
          <div class="rg-guide-card__meta">
            <span class="rg-guide-card__num">0{{ index + 1 }}</span>
            <span class="rg-guide-card__count">
              {{ group.items.length }} {{ zh ? '篇' : group.items.length === 1 ? 'article' : 'articles' }}
            </span>
          </div>
          <h3>{{ group.text }}</h3>
          <p class="rg-guide-card__desc">{{ descriptions[group.id] }}</p>

          <ul class="rg-guide-card__links" :class="{ 'is-two-col': group.items.length > 3 }">
            <li v-for="item in group.items" :key="item.link">
              <RouteLink class="rg-guide-link" :to="item.link">
                <span>{{ item.text }}</span>
                <RgIcon name="arrow-up-right" :size="13" />
              </RouteLink>
            </li>
          </ul>
        </article>

        <article class="rg-guide-card rg-guide-card--cta">
          <div class="rg-guide-card__meta">
            <span class="rg-guide-card__num">06</span>
            <span class="rg-guide-card__count">GitHub</span>
          </div>
          <h3>{{ zh ? '还有问题？' : 'Still stuck?' }}</h3>
          <p class="rg-guide-card__desc">
            {{
              zh
                ? '文档没有覆盖到的地方，或者发现了不符合预期的行为，直接在 GitHub 上提 issue。'
                : 'If a page does not cover your case, or something behaves differently than described, open an issue on GitHub.'
            }}
          </p>
          <div class="rg-guide-card__cta">
            <a class="rg-guide-cta-link" :href="issuesUrl" target="_blank" rel="noopener noreferrer">
              {{ zh ? '在 GitHub 提问' : 'Ask on GitHub' }}
              <RgIcon name="arrow-right" :size="15" />
            </a>
            <a
              class="rg-guide-cta-sub"
              :href="withBase(zh ? '/zh/guide/engines.html' : '/guide/engines.html')"
            >
              {{ zh ? '先看支持的引擎' : 'Check supported engines' }}
            </a>
          </div>
        </article>
      </div>
    </div>
  </section>
</template>

<style scoped>
.rg-guides {
  padding: 92px 0 88px;
  background: var(--rg-bg);
  scroll-margin-top: 64px;
}

.rg-guides__grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 16px;
  margin-top: 44px;
}

.rg-guide-card {
  display: flex;
  flex-direction: column;
  min-height: 276px;
  padding: 22px 22px 18px;
  border: 1px solid var(--rg-line);
  border-radius: 16px;
  background: var(--rg-surface);
  transition:
    border-color 0.18s ease,
    box-shadow 0.18s ease,
    transform 0.18s ease;
}

.rg-guide-card:hover {
  border-color: var(--rg-line-strong);
  box-shadow: var(--rg-shadow-md);
  transform: translateY(-2px);
}

.rg-guide-card__meta {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 20px;
  color: var(--rg-faint);
  font-family: var(--rg-font-mono);
  font-size: 10px;
  letter-spacing: 0.05em;
}

.rg-guide-card__count {
  padding: 2px 7px;
  border: 1px solid var(--rg-line-soft);
  border-radius: 999px;
  background: var(--rg-bg-alt);
  font-size: 9.5px;
  letter-spacing: 0.02em;
}

.rg-guide-card h3 {
  margin: 0 0 7px;
  color: var(--rg-ink);
  font-size: 19px;
  font-weight: 690;
  letter-spacing: -0.025em;
  line-height: 1.3;
}

.rg-guide-card__desc {
  margin: 0 0 20px;
  color: var(--rg-muted);
  font-size: 13px;
  line-height: 1.68;
}

.rg-guide-card__links {
  display: grid;
  gap: 0;
  margin: auto 0 0;
  padding: 0;
  border-top: 1px solid var(--rg-line-soft);
  list-style: none;
}

.rg-guide-card__links.is-two-col {
  grid-template-columns: repeat(2, minmax(0, 1fr));
  column-gap: 14px;
}

.rg-guide-card__links li {
  min-width: 0;
  border-bottom: 1px solid var(--rg-line-soft);
}

.rg-guide-link {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 8px 2px;
  color: var(--rg-text);
  font-size: 12.5px;
  font-weight: 500;
  line-height: 1.4;
  text-decoration: none;
  transition: color 0.14s ease;
}

.rg-guide-link span {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.rg-guide-link :deep(.rg-icon) {
  color: var(--rg-faint);
  opacity: 0;
  transform: translate(-3px, 3px);
  transition:
    opacity 0.14s ease,
    transform 0.14s ease,
    color 0.14s ease;
}

.rg-guide-link:hover {
  color: var(--rg-accent-text);
  text-decoration: none;
}

.rg-guide-link:hover :deep(.rg-icon) {
  color: var(--rg-accent-text);
  opacity: 1;
  transform: translate(0, 0);
}

/* Closing card */
.rg-guide-card--cta {
  position: relative;
  overflow: hidden;
  border-color: transparent;
  background:
    radial-gradient(80% 90% at 100% 0%, rgb(230 80 18 / 34%), transparent 58%),
    linear-gradient(180deg, transparent, rgb(0 0 0 / 16%)),
    #141518;
  color: #f4f1ec;
}

.rg-guide-card--cta:hover {
  border-color: transparent;
  box-shadow: 0 22px 44px -24px rgb(20 12 6 / 55%);
}

.rg-guide-card--cta .rg-guide-card__meta {
  color: rgb(244 241 236 / 42%);
}

.rg-guide-card--cta .rg-guide-card__count {
  border-color: rgb(255 255 255 / 14%);
  background: rgb(255 255 255 / 6%);
  color: rgb(244 241 236 / 65%);
}

.rg-guide-card--cta h3 {
  color: #faf8f4;
  font-size: 22px;
}

.rg-guide-card--cta .rg-guide-card__desc {
  color: rgb(244 241 236 / 64%);
}

.rg-guide-card__cta {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 8px;
  margin-top: auto;
  padding-top: 18px;
  border-top: 1px solid rgb(255 255 255 / 10%);
}

.rg-guide-cta-link {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  padding: 9px 14px;
  border-radius: 9px;
  background: var(--rg-accent);
  color: #fff;
  font-size: 13px;
  font-weight: 650;
  text-decoration: none;
  transition:
    background-color 0.16s ease,
    transform 0.16s ease;
}

.rg-guide-cta-link:hover {
  background: var(--rg-accent-hover);
  color: #fff;
  text-decoration: none;
  transform: translateY(-1px);
}

.rg-guide-cta-sub {
  margin-left: 2px;
  color: rgb(244 241 236 / 58%);
  font-size: 12px;
  text-decoration: none;
}

.rg-guide-cta-sub:hover {
  color: #fff;
  text-decoration: none;
}

@media (max-width: 1020px) {
  .rg-guides {
    padding: 72px 0 68px;
  }

  .rg-guides__grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}

@media (max-width: 680px) {
  .rg-guides {
    padding: 56px 0 52px;
  }

  .rg-guides__grid {
    grid-template-columns: minmax(0, 1fr);
    gap: 12px;
    margin-top: 32px;
  }

  .rg-guide-card {
    min-height: 0;
  }

  .rg-guide-card--cta {
    min-height: 230px;
  }
}

@media (prefers-reduced-motion: reduce) {
  .rg-guide-card,
  .rg-guide-card:hover,
  .rg-guide-link :deep(.rg-icon),
  .rg-guide-cta-link,
  .rg-guide-cta-link:hover {
    transition: none;
    transform: none;
  }
}
</style>
