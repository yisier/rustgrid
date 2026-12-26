<script setup lang="ts">
import { computed } from 'vue'
import { useRoute } from 'vuepress/client'
import RgIcon from '../RgIcon.vue'
import SectionHeading from './SectionHeading.vue'
import { SUPPORTED_ENGINES } from '../../data/navigation'

const route = useRoute()
const zh = computed(() => route.path === '/zh' || route.path.startsWith('/zh/'))

const features = computed(() => [
  {
    id: 'binary',
    icon: 'box',
    title: zh.value ? '一个可执行文件，约 10 MB' : 'One executable, about 10 MB',
    description: zh.value
      ? '用 Rust 与 GPUI 原生绘制，没有 Electron、JVM 或运行时。Windows 版解压后只有一个 RustGrid.exe，冷启动到窗口出现约 0.44 秒。'
      : 'Painted natively with Rust and GPUI — no Electron, no JVM, no runtime. The Windows build is a single RustGrid.exe that opens in about 0.44 seconds.',
    tags: zh.value
      ? ['单一可执行文件', '约 12 MB 安装体积', 'Apache-2.0']
      : ['Single executable', '~12 MB installed', 'Apache-2.0'],
  },
  {
    id: 'familiar',
    icon: 'layout',
    title: zh.value ? '像 Navicat 一样顺手' : 'Familiar by design',
    description: zh.value
      ? '连接树、对象列表、标签页、数据网格、行编辑表单与对话框，都沿用熟悉的位置。第一次打开，就知道下一步该点哪里。'
      : 'Connection tree, object list, tabs, data grid, row form and dialogs stay where Navicat users expect them. You know where to click before the first table opens.',
    tags: zh.value
      ? ['连接树', '标签页工作区', '行编辑表单']
      : ['Connection tree', 'Tabbed workspace', 'Row form'],
  },
  {
    id: 'engines',
    icon: 'database',
    title: zh.value ? '九种引擎，一个界面' : 'Nine engines. One interface.',
    description: zh.value
      ? '原生驱动覆盖 MySQL、MariaDB、PostgreSQL、SQL Server、Oracle、SQLite、ClickHouse、Redis 与 MongoDB，再用通用 ODBC 连接其余数据库。'
      : 'Native drivers for MySQL, MariaDB, PostgreSQL, SQL Server, Oracle, SQLite, ClickHouse, Redis and MongoDB, plus a generic ODBC bridge for everything else.',
    tags: [],
  },
  {
    id: 'grid',
    icon: 'grid',
    title: zh.value ? '为大数据网格而生' : 'Built for large data grids',
    description: zh.value
      ? '每页 1,000 行，支持多选区编辑、筛选排序、字段布局、冻结列与查找替换。一千万行的表，第一页仍在几毫秒内打开。'
      : '1,000-row pages, multi-cell editing, filtering, sorting, field layouts, frozen columns and find-and-replace. A 10-million-row table still opens its first page in a few milliseconds.',
    tags: zh.value
      ? ['每页 1,000 行', '筛选与排序', '冻结列']
      : ['1,000 rows / page', 'Filter & sort', 'Frozen columns'],
  },
  {
    id: 'sql',
    icon: 'terminal',
    title: zh.value ? '完整的 SQL 工作区' : 'A complete SQL workspace',
    description: zh.value
      ? '语法高亮、自动补全、格式化、执行计划、多语句脚本与保存查询。结果直接回到同一个可编辑网格，组查询也能一次运行。'
      : 'Highlighting, completion, formatting, execution plans, multi-statement scripts and saved or grouped queries — with results back in the same editable grid.',
    tags: [],
  },
  {
    id: 'ops',
    icon: 'layers',
    title: zh.value ? '备份、同步与扩展' : 'Back up, sync and extend',
    description: zh.value
      ? '单文件 .rgbak 备份、逐表预览差异的同步，以及向导式导入导出。驱动、连接页与表设计器都是声明式规格，新引擎无需改 UI。'
      : 'Portable .rgbak backups, table-level sync with a diff you preview first, and import/export wizards. Drivers, connection forms and designers are declarative specs — not UI forks.',
    tags: zh.value ? ['.rgbak 备份', '差异预览', '声明式驱动'] : ['.rgbak backup', 'Preview sync', 'Declarative drivers'],
  },
])

const heading = computed(() => ({
  eyebrow: '01 / CAPABILITIES',
  title: zh.value ? '熟悉的工作流，原生的速度。' : 'A familiar workflow. Native speed.',
  description: zh.value
    ? 'RustGrid 不重新发明数据库工具。它把 Navicat 式的布局、顺手的数据网格和完整的 SQL 工作区，装进一个用 Rust 与 GPUI 绘制的原生窗口。'
    : 'RustGrid does not reinvent the database tool. It brings the Navicat layout, a fast data grid and a complete SQL workspace into one native window painted by Rust and GPUI.',
}))
</script>

<template>
  <section id="features" class="rg-features">
    <div class="rg-container">
      <SectionHeading :eyebrow="heading.eyebrow" :title="heading.title" :description="heading.description" />

      <div class="rg-features__grid">
        <article v-for="(feature, index) in features" :key="feature.id" class="rg-feature-card">
          <div class="rg-feature-card__top">
            <span class="rg-feature-card__icon">
              <RgIcon :name="feature.icon" :size="20" />
            </span>
            <span class="rg-feature-card__index">0{{ index + 1 }}</span>
          </div>

          <h3>{{ feature.title }}</h3>
          <p>{{ feature.description }}</p>

          <div class="rg-feature-card__foot">
            <div v-if="feature.id === 'engines'" class="rg-engine-chips">
              <span v-for="engine in SUPPORTED_ENGINES" :key="engine.name" class="rg-engine-chip">
                <i :style="{ background: engine.color }" aria-hidden="true" />
                {{ engine.name }}
              </span>
            </div>

            <pre v-else-if="feature.id === 'sql'" class="rg-feature-code"><code><span class="tok-k">SELECT</span> status, <span class="tok-f">COUNT</span>(*) <span class="tok-k">AS</span> orders
<span class="tok-k">FROM</span> orders
<span class="tok-k">WHERE</span> created_at &gt;= <span class="tok-s">'2026-01-01'</span>
<span class="tok-k">GROUP BY</span> status;</code></pre>

            <div v-else class="rg-tags">
              <span v-for="tag in feature.tags" :key="tag" class="rg-tag">{{ tag }}</span>
            </div>
          </div>
        </article>
      </div>
    </div>
  </section>
</template>

<style scoped>
.rg-features {
  padding: 96px 0 92px;
  background: var(--rg-bg);
  scroll-margin-top: 64px;
}

.rg-features__grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 16px;
  margin-top: 44px;
}

.rg-feature-card {
  display: flex;
  flex-direction: column;
  min-height: 264px;
  padding: 24px 24px 22px;
  border: 1px solid var(--rg-line);
  border-radius: 16px;
  background: var(--rg-surface);
  transition:
    transform 0.2s ease,
    border-color 0.2s ease,
    box-shadow 0.2s ease;
}

.rg-feature-card:hover {
  border-color: var(--rg-line-strong);
  box-shadow: var(--rg-shadow-md);
  transform: translateY(-2px);
}

.rg-feature-card__top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 22px;
}

.rg-feature-card__icon {
  display: grid;
  place-items: center;
  width: 40px;
  height: 40px;
  border: 1px solid var(--rg-line);
  border-radius: 10px;
  background: var(--rg-bg-alt);
  color: var(--rg-ink);
}

.rg-feature-card:first-child .rg-feature-card__icon {
  border-color: transparent;
  background: var(--rg-accent-soft);
  color: var(--rg-accent-text);
}

.rg-feature-card__index {
  color: var(--rg-faint);
  font-family: var(--rg-font-mono);
  font-size: 10.5px;
  letter-spacing: 0.04em;
}

.rg-feature-card h3 {
  margin: 0 0 8px;
  color: var(--rg-ink);
  font-size: 18px;
  font-weight: 690;
  letter-spacing: -0.022em;
  line-height: 1.35;
}

.rg-feature-card p {
  margin: 0;
  color: var(--rg-muted);
  font-size: 13.5px;
  line-height: 1.74;
  text-wrap: pretty;
}

.rg-feature-card__foot {
  margin-top: auto;
  padding-top: 20px;
}

.rg-tags {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}

.rg-tag {
  padding: 4px 8px;
  border: 1px solid var(--rg-line-soft);
  border-radius: 6px;
  background: var(--rg-bg-alt);
  color: var(--rg-muted);
  font-size: 11.5px;
  font-weight: 500;
  line-height: 1.4;
}

.rg-engine-chips {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
}

.rg-engine-chip {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 3px 7px 3px 5px;
  border: 1px solid var(--rg-line-soft);
  border-radius: 6px;
  background: var(--rg-bg-alt);
  color: var(--rg-text);
  font-size: 10.5px;
  font-weight: 500;
  line-height: 1.4;
}

.rg-engine-chip i {
  width: 6px;
  height: 6px;
  border-radius: 50%;
}

.rg-feature-code {
  margin: 0;
  padding: 12px 14px;
  overflow-x: auto;
  border-radius: 10px;
  background: #121418;
  color: #e8e4dd;
  font-family: var(--rg-font-mono);
  font-size: 11px;
  line-height: 1.65;
  tab-size: 2;
}

.rg-feature-code .tok-k {
  color: #ff8b57;
}

.rg-feature-code .tok-f {
  color: #82b4ff;
}

.rg-feature-code .tok-s {
  color: #8fd696;
}

@media (max-width: 1020px) {
  .rg-features {
    padding: 76px 0 72px;
  }

  .rg-features__grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}

@media (max-width: 660px) {
  .rg-features {
    padding: 60px 0 56px;
  }

  .rg-features__grid {
    grid-template-columns: minmax(0, 1fr);
    gap: 12px;
    margin-top: 32px;
  }

  .rg-feature-card {
    min-height: 0;
    padding: 20px;
  }
}

@media (prefers-reduced-motion: reduce) {
  .rg-feature-card,
  .rg-feature-card:hover {
    transition: none;
    transform: none;
  }
}
</style>
