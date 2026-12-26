<script setup lang="ts">
import { computed, nextTick, ref } from 'vue'
import { useRoute } from 'vuepress/client'
import RgIcon from '../RgIcon.vue'
import { SUPPORTED_ENGINES } from '../../data/navigation'
import tablesZh from '../../../zh/guide/assets/zh/tables.png'
import queriesZh from '../../../zh/guide/assets/zh/queries.png'
import designerZh from '../../../zh/guide/assets/zh/table-designer.png'
import opsZh from '../../../zh/guide/assets/zh/sync.png'
import tablesEn from '../../../guide/assets/en/tables.png'
import queriesEn from '../../../guide/assets/en/queries.png'
import designerEn from '../../../guide/assets/en/table-designer.png'
import opsEn from '../../../guide/assets/en/sync.png'

const route = useRoute()
const zh = computed(() => route.path === '/zh' || route.path.startsWith('/zh/'))

const SHOWCASE_IMAGES: Record<'zh' | 'en', Record<string, string>> = {
  zh: { 'tables.png': tablesZh, 'queries.png': queriesZh, 'table-designer.png': designerZh, 'sync.png': opsZh },
  en: { 'tables.png': tablesEn, 'queries.png': queriesEn, 'table-designer.png': designerEn, 'sync.png': opsEn },
}

interface ShowcaseTab {
  id: 'tables' | 'queries' | 'designer' | 'ops'
  kicker: string
  label: string
  mediaLabel: string
  image: string
  width: number
  height: number
  alt: string
  title: string
  description: string
  bullets: string[]
}

const tabs = computed<ShowcaseTab[]>(() => [
  {
    id: 'tables',
    kicker: 'TABLE GRID',
    label: zh.value ? '数据网格' : 'Data grid',
    mediaLabel: zh.value ? 'orders — 数据网格' : 'orders — data grid',
    image: 'tables.png',
    width: 1580,
    height: 988,
    alt: zh.value ? '表数据网格、记录工具栏与分页器' : 'Table data grid with record toolbar and pager',
    title: zh.value
      ? '像电子表格一样编辑，像数据库工具一样可靠。'
      : 'Edit like a spreadsheet. Stay safe like a database tool.',
    description: zh.value
      ? '每张表都以分页网格打开，直接输入即可修改。Enter 或 Tab 提交单元格，离开行时按需自动保存；筛选、排序、字段布局与查找替换都在同一个网格里完成。'
      : 'Every table opens as a paged grid and edits in place. Enter or Tab commits a cell, rows auto-save as you leave them, and filtering, sorting, field layouts and find-and-replace live in the same grid.',
    bullets: zh.value
      ? ['每页 1,000 行，虚拟滚动保持顺滑', '多选区编辑、整行复制与批量粘贴', '待提交修改高亮，确认后一次写入']
      : ['1,000 rows per page with smooth virtual scrolling', 'Multi-cell selection, row duplication and paste', 'Pending edits stay highlighted until you save'],
  },
  {
    id: 'queries',
    kicker: 'SQL EDITOR',
    label: zh.value ? 'SQL 查询' : 'SQL editor',
    mediaLabel: zh.value ? 'query.sql — 结果网格' : 'query.sql — result grid',
    image: 'queries.png',
    width: 1580,
    height: 988,
    alt: zh.value ? 'SQL 查询编辑器与可编辑结果网格' : 'SQL query editor with an editable result grid',
    title: zh.value
      ? '写 SQL，马上拿回可以继续编辑的结果。'
      : 'Write SQL and get editable results straight back.',
    description: zh.value
      ? '查询编辑器提供语法高亮、自动补全、格式化与执行计划。单表结果直接复用数据网格，多结果集各占一个标签页，保存查询还能按连接分组运行。'
      : 'The query editor brings highlighting, completion, formatting and execution plans. Single-table results reuse the editable grid, multiple result sets get their own tabs, and saved or grouped queries run across connections.',
    bullets: zh.value
      ? ['多引擎方言高亮、补全与 SQL 美化', '解释执行计划、多语句与脚本文件运行', '保存查询、组查询与结果导出']
      : ['Dialect-aware highlighting, completion and formatting', 'Explain plans, multi-statement and script runs', 'Saved queries, group queries and result export'],
  },
  {
    id: 'designer',
    kicker: 'TABLE DESIGNER',
    label: zh.value ? '表设计器' : 'Table designer',
    mediaLabel: zh.value ? 'orders — 表设计器' : 'orders — table designer',
    image: 'table-designer.png',
    width: 1580,
    height: 988,
    alt: zh.value ? '表设计器的字段、索引与 SQL 预览' : 'Table designer with fields, indexes and SQL preview',
    title: zh.value
      ? '改结构之前，先看到将要执行的 DDL。'
      : 'See the exact DDL before anything touches the server.',
    description: zh.value
      ? '字段、索引、主键、外键与检查约束分栏编辑。类型、可空、默认值与注释一目了然；每个引擎只显示它真正支持的选项，保存前还能预览完整 SQL。'
      : 'Fields, indexes, keys, checks and comments are edited side by side. Each engine only offers the options it actually honours, and the complete SQL is previewed before anything is sent.',
    bullets: zh.value
      ? ['字段网格支持复制、粘贴与多行操作', '索引、键与检查约束独立编辑', '撤销与重做，保存前实时预览 SQL']
      : ['Copy, paste and multi-row field operations', 'Indexes, keys and checks in their own grids', 'Undo and redo with a live SQL preview'],
  },
  {
    id: 'ops',
    kicker: 'BACKUP & SYNC',
    label: zh.value ? '备份与同步' : 'Backup & sync',
    mediaLabel: zh.value ? 'sync — 差异预览' : 'sync — difference preview',
    image: 'sync.png',
    width: 1382,
    height: 880,
    alt: zh.value ? '同步窗口并排比较源库与目标库' : 'Sync window comparing source and target databases',
    title: zh.value
      ? '重要的操作，先预览，再执行。'
      : 'For the operations that matter: preview first, write second.',
    description: zh.value
      ? '备份写成一个可移植的 .rgbak 文件，包含结构与数据。同步先比较源库与目标库，逐表、逐行展示差异，只写入你确认的变更；导入导出则由向导完成。'
      : 'Backups become one portable .rgbak file with schema and rows. Sync compares source and target first, shows every difference and writes only what you approve, while wizards handle import and export.',
    bullets: zh.value
      ? ['.rgbak 单文件备份与还原', '跨引擎比较、差异筛选与选择性写入', '导入导出支持 CSV、XLSX、SQL 等格式']
      : ['Single-file .rgbak backup and restore', 'Cross-engine comparison with selective apply', 'Import and export for CSV, XLSX, SQL and more'],
  },
])

const activeId = ref<ShowcaseTab['id']>('tables')
const activeTab = computed(() => tabs.value.find((tab) => tab.id === activeId.value) ?? tabs.value[0])

function onTabKeydown(event: KeyboardEvent, index: number): void {
  let next = index
  if (event.key === 'ArrowRight' || event.key === 'ArrowDown') next = (index + 1) % tabs.value.length
  else if (event.key === 'ArrowLeft' || event.key === 'ArrowUp') {
    next = (index - 1 + tabs.value.length) % tabs.value.length
  } else if (event.key === 'Home') next = 0
  else if (event.key === 'End') next = tabs.value.length - 1
  else return
  event.preventDefault()
  activeId.value = tabs.value[next].id
  nextTick(() => {
    document.getElementById(`showcase-tab-${tabs.value[next].id}`)?.focus()
  })
}

const imageUrl = (file: string) =>
  (zh.value ? SHOWCASE_IMAGES.zh : SHOWCASE_IMAGES.en)[file] ?? ''

const heading = computed(() => ({
  eyebrow: '02 / WORKBENCH',
  title: zh.value
    ? '一个窗口，覆盖完整的数据库工作流。'
    : 'One window for the entire database workflow.',
  description: zh.value
    ? '从连接、浏览、编辑到备份与同步，每个模块都共用同一套布局和同一份网格。切换功能时，不需要重新学习一遍界面。'
    : 'From connecting and browsing to editing, backup and sync, every module shares one layout and one grid. Moving between them never means learning a new interface.',
}))
</script>

<template>
  <section class="rg-showcase" aria-labelledby="showcase-title">
    <div class="rg-container">
      <div class="rg-showcase__panel">
        <div class="rg-showcase__top">
          <div>
            <p class="rg-showcase__eyebrow">{{ heading.eyebrow }}</p>
            <h2 id="showcase-title" class="rg-showcase__title">{{ heading.title }}</h2>
          </div>
          <p class="rg-showcase__intro">{{ heading.description }}</p>
        </div>

        <div class="rg-show-tabs" role="tablist" :aria-label="zh ? 'RustGrid 功能模块' : 'RustGrid modules'">
          <button
            v-for="(tab, index) in tabs"
            :id="`showcase-tab-${tab.id}`"
            :key="tab.id"
            type="button"
            role="tab"
            class="rg-show-tab"
            :class="{ 'is-active': activeId === tab.id }"
            :aria-selected="activeId === tab.id"
            aria-controls="showcase-panel"
            :tabindex="activeId === tab.id ? 0 : -1"
            @click="activeId = tab.id"
            @keydown="onTabKeydown($event, index)"
          >
            <span class="rg-show-tab__index">0{{ index + 1 }}</span>
            <span class="rg-show-tab__body">
              <span class="rg-show-tab__label">{{ tab.label }}</span>
              <span class="rg-show-tab__kicker">{{ tab.kicker }}</span>
            </span>
            <span class="rg-show-tab__arrow" aria-hidden="true">
              <RgIcon name="arrow-right" :size="15" />
            </span>
          </button>
        </div>

        <div class="rg-showcase__grid">
          <div
            id="showcase-panel"
            class="rg-show-copy"
            role="tabpanel"
            tabindex="0"
            :aria-labelledby="`showcase-tab-${activeTab.id}`"
          >
            <Transition name="rg-show-fade" mode="out-in">
              <div :key="activeTab.id">
                <h3>{{ activeTab.title }}</h3>
                <p>{{ activeTab.description }}</p>
                <ul>
                  <li v-for="bullet in activeTab.bullets" :key="bullet">
                    <span class="rg-show-copy__check" aria-hidden="true">
                      <RgIcon name="check" :size="12" :stroke-width="2.4" />
                    </span>
                    <span>{{ bullet }}</span>
                  </li>
                </ul>
              </div>
            </Transition>
          </div>

          <div class="rg-showcase__media">
            <div class="rg-show-window">
              <div class="rg-show-window__bar">
                <span class="rg-show-window__dots" aria-hidden="true"><i /><i /><i /></span>
                <span class="rg-show-window__title">{{ activeTab.mediaLabel }}</span>
                <span class="rg-show-window__tag">LIVE UI</span>
              </div>
              <div class="rg-show-window__screen">
                <Transition name="rg-show-fade" mode="out-in">
                  <img
                    :key="activeTab.id"
                    :src="imageUrl(activeTab.image)"
                    :alt="activeTab.alt"
                    :width="activeTab.width"
                    :height="activeTab.height"
                    loading="lazy"
                    decoding="async"
                  />
                </Transition>
              </div>
            </div>
          </div>
        </div>

        <div class="rg-showcase__engines">
          <span class="rg-showcase__engines-label">{{
            zh ? '原生驱动 + 通用 ODBC' : 'Native drivers + generic ODBC'
          }}</span>
          <ul>
            <li v-for="engine in SUPPORTED_ENGINES" :key="engine.name">
              <i :style="{ background: engine.color }" aria-hidden="true" />
              {{ engine.name }}
            </li>
          </ul>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped>
.rg-showcase {
  padding: 0 0 96px;
  background: var(--rg-bg);
}

.rg-showcase__panel {
  position: relative;
  overflow: hidden;
  padding: 48px 48px 30px;
  border: 1px solid rgb(255 255 255 / 9%);
  border-radius: 24px;
  background:
    radial-gradient(58% 72% at 88% 12%, rgb(230 80 18 / 22%), transparent 62%),
    linear-gradient(rgb(255 255 255 / 4.5%) 1px, transparent 1px) 0 0 / 100% 52px,
    linear-gradient(90deg, rgb(255 255 255 / 4.5%) 1px, transparent 1px) 0 0 / 52px 100%,
    #111214;
  box-shadow: 0 36px 80px -46px rgb(20 12 6 / 55%);
  color: #f4f1ec;
}

.rg-showcase__top {
  display: grid;
  grid-template-columns: minmax(0, 1.22fr) minmax(0, 0.78fr);
  gap: 28px 56px;
  align-items: end;
  margin-bottom: 30px;
}

.rg-showcase__eyebrow {
  margin: 0 0 14px;
  color: #ff9162;
  font-family: var(--rg-font-mono);
  font-size: 10.5px;
  font-weight: 600;
  letter-spacing: 0.12em;
}

.rg-showcase__title {
  max-width: 720px;
  margin: 0;
  padding-bottom: 0;
  border-bottom: 0;
  color: #faf8f4;
  font-size: clamp(1.75rem, 2.75vw, 2.25rem);
  font-weight: 720;
  letter-spacing: -0.035em;
  line-height: 1.18;
  text-wrap: balance;
}

.rg-showcase__intro {
  margin: 0;
  color: rgb(244 241 236 / 62%);
  font-size: 13.5px;
  line-height: 1.78;
}

.rg-showcase__grid {
  display: grid;
  grid-template-columns: minmax(0, 0.82fr) minmax(0, 1.18fr);
  gap: 48px;
  align-items: center;
}

.rg-show-tabs {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 5px;
  margin-bottom: 32px;
  padding: 5px;
  border: 1px solid rgb(255 255 255 / 9%);
  border-radius: 13px;
  background: rgb(255 255 255 / 3%);
}

.rg-show-tab {
  display: grid;
  grid-template-columns: 22px minmax(0, 1fr) 18px;
  align-items: center;
  gap: 8px;
  width: 100%;
  padding: 9px 10px;
  border: 1px solid transparent;
  border-radius: 9px;
  background: transparent;
  color: rgb(244 241 236 / 58%);
  cursor: pointer;
  text-align: left;
  transition:
    background-color 0.16s ease,
    border-color 0.16s ease,
    color 0.16s ease;
}

.rg-show-tab:hover {
  background: rgb(255 255 255 / 4.5%);
  color: rgb(244 241 236 / 88%);
}

.rg-show-tab.is-active {
  border-color: rgb(255 255 255 / 11%);
  background: rgb(255 255 255 / 9%);
  box-shadow: 0 8px 20px -14px rgb(0 0 0 / 70%);
  color: #fff;
}

.rg-show-tab:focus-visible {
  outline: 2px solid #ff9162;
  outline-offset: 2px;
}

.rg-show-tab__index {
  color: rgb(244 241 236 / 34%);
  font-family: var(--rg-font-mono);
  font-size: 10px;
}

.rg-show-tab.is-active .rg-show-tab__index {
  color: #ff9162;
}

.rg-show-tab__body {
  display: flex;
  flex-direction: column;
  gap: 1px;
  min-width: 0;
}

.rg-show-tab__label {
  font-size: 14px;
  font-weight: 600;
  letter-spacing: -0.01em;
}

.rg-show-tab__kicker {
  color: rgb(244 241 236 / 36%);
  font-family: var(--rg-font-mono);
  font-size: 9px;
  font-weight: 500;
  letter-spacing: 0.1em;
}

.rg-show-tab__arrow {
  display: grid;
  place-items: center;
  color: #ff9162;
  opacity: 0;
  transform: translateX(-4px);
  transition:
    opacity 0.16s ease,
    transform 0.16s ease;
}

.rg-show-tab.is-active .rg-show-tab__arrow {
  opacity: 1;
  transform: translateX(0);
}

.rg-show-copy {
  min-height: 280px;
  padding-right: 4px;
}

.rg-show-copy h3 {
  margin: 0 0 12px;
  color: #faf8f4;
  font-size: 22px;
  font-weight: 660;
  letter-spacing: -0.025em;
  line-height: 1.35;
  text-wrap: balance;
}

.rg-show-copy p {
  margin: 0;
  color: rgb(244 241 236 / 64%);
  font-size: 13px;
  line-height: 1.78;
}

.rg-show-copy ul {
  display: flex;
  flex-direction: column;
  gap: 9px;
  margin: 18px 0 0;
  padding: 0;
  list-style: none;
}

.rg-show-copy li {
  display: flex;
  align-items: flex-start;
  gap: 9px;
  color: rgb(244 241 236 / 82%);
  font-size: 12.5px;
  line-height: 1.55;
}

.rg-show-copy__check {
  display: grid;
  flex: none;
  place-items: center;
  width: 18px;
  height: 18px;
  margin-top: 1px;
  border-radius: 50%;
  background: rgb(230 80 18 / 22%);
  color: #ff9a70;
}

.rg-showcase__media {
  position: relative;
  min-width: 0;
}

.rg-show-window {
  overflow: hidden;
  border: 1px solid rgb(255 255 255 / 12%);
  border-radius: 14px;
  background: #0c0d10;
  box-shadow:
    0 0 0 1px rgb(0 0 0 / 30%),
    0 34px 70px -34px rgb(0 0 0 / 85%);
}

.rg-show-window__bar {
  display: flex;
  align-items: center;
  gap: 10px;
  height: 35px;
  padding: 0 12px;
  border-bottom: 1px solid rgb(255 255 255 / 8%);
  background: #16181d;
  color: rgb(244 241 236 / 52%);
}

.rg-show-window__dots {
  display: inline-flex;
  flex: none;
  gap: 5px;
}

.rg-show-window__dots i {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: #3a3e47;
}

.rg-show-window__dots i:nth-child(1) {
  background: #ff5f57;
}

.rg-show-window__dots i:nth-child(2) {
  background: #febc2e;
}

.rg-show-window__dots i:nth-child(3) {
  background: #28c840;
}

.rg-show-window__title {
  flex: 1;
  overflow: hidden;
  font-size: 10.5px;
  font-weight: 500;
  text-align: center;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.rg-show-window__tag {
  flex: none;
  padding: 2px 6px;
  border-radius: 4px;
  background: rgb(230 80 18 / 20%);
  color: #ff9a70;
  font-family: var(--rg-font-mono);
  font-size: 8px;
  font-weight: 600;
  letter-spacing: 0.08em;
}

.rg-show-window__screen {
  background: #fff;
}

.rg-show-window__screen img {
  display: block;
  width: 100%;
  height: auto;
}

.rg-showcase__engines {
  display: flex;
  align-items: center;
  gap: 22px;
  margin-top: 38px;
  padding-top: 20px;
  border-top: 1px solid rgb(255 255 255 / 9%);
}

.rg-showcase__engines-label {
  flex: none;
  color: rgb(244 241 236 / 38%);
  font-family: var(--rg-font-mono);
  font-size: 9.5px;
  font-weight: 500;
  letter-spacing: 0.1em;
  text-transform: uppercase;
}

.rg-showcase__engines ul {
  display: flex;
  flex-wrap: wrap;
  gap: 8px 18px;
  margin: 0;
  padding: 0;
  list-style: none;
}

.rg-showcase__engines li {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  color: rgb(244 241 236 / 68%);
  font-size: 11.5px;
  font-weight: 500;
  white-space: nowrap;
}

.rg-showcase__engines li i {
  width: 6px;
  height: 6px;
  border-radius: 50%;
}

.rg-show-fade-enter-active,
.rg-show-fade-leave-active {
  transition:
    opacity 0.16s ease,
    transform 0.16s ease;
}

.rg-show-fade-enter-from {
  opacity: 0;
  transform: translateY(4px);
}

.rg-show-fade-leave-to {
  opacity: 0;
  transform: translateY(-3px);
}

@media (max-width: 1020px) {
  .rg-showcase {
    padding-bottom: 72px;
  }

  .rg-showcase__panel {
    padding: 36px 32px 26px;
  }

  .rg-showcase__top {
    grid-template-columns: minmax(0, 1fr);
    gap: 14px;
    margin-bottom: 30px;
  }

  .rg-showcase__grid {
    grid-template-columns: minmax(0, 1fr);
    gap: 28px;
  }

  .rg-show-tabs {
    margin-bottom: 26px;
  }

  .rg-show-copy {
    min-height: 0;
    padding-right: 0;
  }
}

@media (max-width: 780px) {
  .rg-show-tabs {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}

@media (max-width: 660px) {
  .rg-showcase {
    padding-bottom: 56px;
  }

  .rg-showcase__panel {
    padding: 26px 18px 20px;
    border-radius: 18px;
  }

  .rg-showcase__title {
    font-size: 1.65rem;
  }

  .rg-show-tab {
    grid-template-columns: 20px minmax(0, 1fr) 16px;
    gap: 6px;
    padding: 8px 9px;
  }

  .rg-show-tab__label {
    font-size: 13px;
  }

  .rg-show-tab__kicker {
    font-size: 8px;
    letter-spacing: 0.06em;
  }

  .rg-showcase__engines {
    flex-direction: column;
    align-items: flex-start;
    gap: 12px;
  }
}

@media (prefers-reduced-motion: reduce) {
  .rg-show-tab,
  .rg-show-tab__arrow,
  .rg-show-fade-enter-active,
  .rg-show-fade-leave-active {
    transition: none;
  }
}
</style>
