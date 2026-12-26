<script setup>
import { computed, ref } from 'vue'
import { usePageData } from 'vuepress/client'
import bench from '../data/bench.json'
import releases from '../data/releases.json'
import { directDownloadUrl } from '../data/downloads'
import RgIcon from './RgIcon.vue'
import SectionHeading from './home/SectionHeading.vue'

const page = usePageData()
const zh = computed(() => page.value.path === '/zh' || page.value.path.startsWith('/zh/'))
const t = (en, cn) => (zh.value ? cn : en)

const ENGINE_LABELS = {
  mysql: 'MySQL',
  postgresql: 'PostgreSQL',
  clickhouse: 'ClickHouse',
  mongodb: 'MongoDB',
  oracle: 'Oracle',
  sqlite: 'SQLite',
}
const ENGINE_ORDER = ['mysql', 'postgresql', 'clickhouse', 'mongodb', 'oracle', 'sqlite']
const ENGINE_COLORS = {
  mysql: '#0ea5b7',
  postgresql: '#3b6cff',
  clickhouse: '#d9a400',
  mongodb: '#16a34a',
  oracle: '#e5484d',
  sqlite: '#64748b',
}

const engines = computed(() =>
  ENGINE_ORDER.filter((id) => bench.engines?.[id]).map((id) => ({
    id,
    label: ENGINE_LABELS[id],
    version: bench.engines[id].version,
    color: ENGINE_COLORS[id],
  })),
)

const dataset = ref('orders_10m')

const datasetLabel = (key) =>
  key === 'orders_10m' ? t('10 million rows', '1,000 万行') : t('1 million rows', '100 万行')

const metrics = computed(() => {
  const list = [
    {
      key: 'first_page_ms',
      name: t('First page — 1,000 rows', '首屏 — 1,000 行'),
      hint: t('rows shown before COUNT(*) finishes', '先显示数据，COUNT(*) 在后台统计'),
      short: t('First page', '首屏'),
    },
    {
      key: 'deep_100k_ms',
      name: t('Page 101 — offset 100,000', '第 101 页 — 偏移 100,000'),
      hint: t('deep pagination', '深分页'),
      short: t('Offset 100k', '偏移 10 万'),
    },
    ...(dataset.value === 'orders_10m'
      ? [
          {
            key: 'deep_1m_ms',
            name: t('Page 1,001 — offset 1,000,000', '第 1,001 页 — 偏移 1,000,000'),
            hint: t('deepest page in the run', '最深的翻页'),
            short: t('Offset 1M', '偏移 100 万'),
          },
        ]
      : []),
    {
      key: 'point_ms',
      name: t('Primary-key lookup', '主键查找'),
      hint: t('average of 30 lookups', '30 次查询取平均'),
      short: t('Point lookup', '主键查找'),
    },
    {
      key: 'filtered_ms',
      name: t('Filter + sort — 100 rows', '筛选 + 排序 — 100 行'),
      hint: t('status = paid, newest first', 'status = paid，按时间倒序'),
      short: t('Filter + sort', '筛选排序'),
    },
    {
      key: 'count_ms',
      name: 'COUNT(*)',
      hint: t('full table', '全表统计'),
      short: 'COUNT(*)',
    },
  ]
  return list
})

const tableRows = computed(() => bench.engines?.['mysql']?.tables?.[dataset.value]?.rows ?? null)
const rowCountText = computed(() =>
  typeof tableRows.value === 'number' ? tableRows.value.toLocaleString('en-US') : '',
)

function valueFor(engineId, key) {
  const ops = bench.engines?.[engineId]?.tables?.[dataset.value]?.ops
  return ops?.[key] ?? null
}

function bestOf(key) {
  let best = Infinity
  for (const engine of engines.value) {
    const value = valueFor(engine.id, key)
    if (typeof value === 'number' && value > 0 && value < best) best = value
  }
  return best
}

function barsFor(key) {
  const rows = engines.value
    .map((engine) => ({ ...engine, value: valueFor(engine.id, key) }))
    .filter((row) => typeof row.value === 'number')
  const max = Math.max(...rows.map((row) => row.value), 0.001)
  return rows.map((row) => ({
    ...row,
    width: Math.max(3, (row.value / max) * 100),
  }))
}

function fmtMs(value) {
  if (typeof value !== 'number') return '—'
  if (value < 10) return value.toFixed(2)
  if (value < 100) return value.toFixed(1)
  return Math.round(value).toLocaleString('en-US')
}

function versionLabel(engine) {
  if (engine.id === 'oracle') {
    const match = engine.version.match(/\d+(\.\d+){2,}/)
    return match ? match[0] : engine.version
  }
  return engine.version
}

function fmtMb(bytes) {
  return (bytes / 1_000_000).toFixed(1)
}

const zhPlatform = {
  'Windows x64': 'Windows x64',
  'Windows ARM64': 'Windows ARM64',
  'Linux x64': 'Linux x64',
  'Linux ARM64': 'Linux ARM64',
  'macOS Intel': 'macOS Intel',
  'macOS Apple Silicon': 'macOS Apple Silicon',
}

const sizes = computed(() => {
  const source = zh.value ? 'cnb' : 'github'
  const rows = [...(releases.assets ?? [])].sort((a, b) => a.bytes - b.bytes)
  const max = Math.max(...rows.map((row) => row.bytes), 1)
  return rows.map((row) => ({
    ...row,
    label: zh.value ? (zhPlatform[row.platform] ?? row.platform) : row.platform,
    mb: fmtMb(row.bytes),
    width: Math.max(4, (row.bytes / max) * 100),
    url: directDownloadUrl(source, row.file),
  }))
})

const windowsSize = computed(() => {
  const row = (releases.assets ?? []).find((asset) => asset.file.includes('windows-x64'))
  return row ? fmtMb(row.bytes) : '—'
})

const runtime = computed(() => releases.runtime ?? {})
const startupText = computed(() => {
  const value = runtime.value.startup_ms
  if (!value) return '—'
  return value >= 1000 ? `${(value / 1000).toFixed(2)} s` : `${Math.round(value)} ms`
})
const memoryText = computed(() => {
  const value = runtime.value.idle_memory_mb
  return value ? `${value.toFixed(1)} MB` : '—'
})
const installedText = computed(() => {
  const value = runtime.value.installed_mb
  return value ? `${value.toFixed(1)} MB` : '—'
})

const facts = computed(() => [
  {
    key: 'download',
    value: `~${windowsSize.value}`,
    unit: 'MB',
    label: t('Windows x64 archive', 'Windows x64 压缩包'),
    note: t('direct download from Releases', '从 Releases 直接下载'),
    accent: true,
  },
  {
    key: 'startup',
    value: startupText.value,
    unit: '',
    label: t('Cold start', '冷启动'),
    note: t('until the main window appears', '直到主窗口出现'),
  },
  {
    key: 'memory',
    value: memoryText.value,
    unit: '',
    label: t('Idle memory', '空闲内存'),
    note: t('working set with one connection', '保持一条连接时的工作集'),
  },
  {
    key: 'installed',
    value: installedText.value,
    unit: '',
    label: t('Installed size', '安装体积'),
    note: t('one RustGrid executable', '只有一个 RustGrid 可执行文件'),
  },
])

const envItems = computed(() => [
  {
    label: t('Machine', '测试机器'),
    value: 'Windows 11 · WSL2 · 6 vCPU · 12 GB RAM',
  },
  {
    label: t('Table', '数据表'),
    value: t(
      'orders — id, user_id, status, amount, created_at, note',
      'orders — id, user_id, status, amount, created_at, note',
    ),
  },
  {
    label: t('Index & rows', '索引与行数'),
    value: `(status, created_at) · ${rowCountText.value} ${t('rows', '行')}`,
  },
  {
    label: t('Engines', '参与引擎'),
    value: engines.value.map((engine) => engine.label).join(' · '),
  },
  {
    label: t('Method', '测试方法'),
    value: t('1 warm-up + 3 runs, median · tools/rgbench', '1 次预热 + 3 次运行，取中位数 · tools/rgbench'),
  },
])

const heading = computed(() => ({
  eyebrow: '03 / PERFORMANCE',
  title: zh.value ? '为千万行数据而设计。' : 'Measured on ten million rows.',
  description: zh.value
    ? '每个数字都通过 RustGrid 自己的驱动栈执行：同一张六列表、同一台机器，每组 1 次预热加 3 次运行取中位数。首屏时间不包含 COUNT(*)。'
    : 'Every number runs through RustGrid’s own driver stack on the same six-column table and the same machine: one warm-up plus three runs, median reported. First-page time excludes COUNT(*).',
}))
</script>

<template>
  <section id="benchmark" class="rg-bench">
    <div class="rg-container">
      <SectionHeading :eyebrow="heading.eyebrow" :title="heading.title" :description="heading.description">
        <div class="bench-controls">
          <div class="bench-seg" role="group" :aria-label="t('Dataset size', '数据规模')">
            <button
              v-for="key in ['orders_1m', 'orders_10m']"
              :key="key"
              type="button"
              :class="{ 'is-active': dataset === key }"
              :aria-pressed="dataset === key"
              @click="dataset = key"
            >
              {{ datasetLabel(key) }}
            </button>
          </div>
          <span class="bench-controls__meta">orders · {{ rowCountText }} {{ t('rows', '行') }}</span>
        </div>
      </SectionHeading>

      <div class="bench-facts">
        <div v-for="fact in facts" :key="fact.key" class="bench-fact" :class="{ 'bench-fact--accent': fact.accent }">
          <span class="bench-fact__label">{{ fact.label }}</span>
          <span class="bench-fact__value">{{ fact.value }}<small v-if="fact.unit"> {{ fact.unit }}</small></span>
          <span class="bench-fact__note">{{ fact.note }}</span>
        </div>
      </div>

      <div v-if="engines.length" class="bench-metrics">
        <article v-for="metric in metrics" :key="metric.key" class="bench-card">
          <header class="bench-card__head">
            <h3>{{ metric.name }}</h3>
            <span>{{ metric.hint }}</span>
          </header>
          <div class="bench-bars">
            <div v-for="row in barsFor(metric.key)" :key="row.id" class="bench-bar">
              <span class="bench-bar__label">
                <i :style="{ background: row.color }" aria-hidden="true" />
                <span class="bench-bar__name">{{ row.label }}</span>
                <em v-if="valueFor(row.id, metric.key) === bestOf(metric.key)">{{ t('fastest', '最快') }}</em>
              </span>
              <span class="bench-bar__track">
                <span class="bench-bar__fill" :style="{ width: `${row.width}%`, background: row.color }" />
              </span>
              <span class="bench-bar__value">{{ fmtMs(row.value) }}<small>ms</small></span>
            </div>
          </div>
        </article>
      </div>
      <p v-else class="bench-empty">{{ t('Run tools/rgbench to fill this report.', '运行 tools/rgbench 生成这份报告。') }}</p>

      <div class="bench-details">
        <details class="bench-detail">
          <summary>
            <span>
              <b>{{ t('All operations', '全部操作明细') }}</b>
              <small>{{ t('Every metric and engine in this run', '本次测试的所有指标与引擎') }}</small>
            </span>
            <RgIcon name="chevron-down" :size="17" />
          </summary>
          <div class="bench-table-wrap">
            <table>
              <thead>
                <tr>
                  <th>{{ t('Engine', '引擎') }}</th>
                  <th v-for="metric in metrics" :key="metric.key" class="is-num">{{ metric.short }}</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="engine in engines" :key="engine.id">
                  <td>
                    <i :style="{ background: engine.color }" aria-hidden="true" />
                    <span class="bench-table-engine">{{ engine.label }}</span>
                    <span class="bench-table-version" :title="engine.version">{{ versionLabel(engine) }}</span>
                  </td>
                  <td v-for="metric in metrics" :key="metric.key" class="is-num">
                    {{ fmtMs(valueFor(engine.id, metric.key)) }}
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </details>

        <details class="bench-detail">
          <summary>
            <span>
              <b>{{ t('Download sizes', '各平台安装包') }}</b>
              <small>{{ t(`Release ${releases.version} archives, click to download`, `版本 ${releases.version} 压缩包，点击直接下载`) }}</small>
            </span>
            <RgIcon name="chevron-down" :size="17" />
          </summary>
          <div class="bench-sizes">
            <a
              v-for="row in sizes"
              :key="row.file"
              class="bench-size"
              :href="row.url"
              :title="t(`Download ${row.file}`, `下载 ${row.file}`)"
            >
              <span class="bench-size__label">{{ row.label }}</span>
              <span class="bench-size__track"><span class="bench-size__fill" :style="{ width: `${row.width}%` }" /></span>
              <span class="bench-size__value">{{ row.mb }} MB</span>
            </a>
          </div>
        </details>
      </div>

      <div class="bench-env">
        <div v-for="item in envItems" :key="item.label" class="bench-env__item">
          <span class="bench-env__label">{{ item.label }}</span>
          <span class="bench-env__value">{{ item.value }}</span>
        </div>
      </div>

      <p class="bench-footnote">
        {{
          t(
            'SQL Server, MariaDB and Redis are not part of this run. Databases ran one at a time in Docker on one machine; numbers are indicative comparisons, not production guarantees.',
            '本次测试不包含 SQL Server、MariaDB 与 Redis。各数据库在同一台机器的 Docker 中依次运行，数据用于横向参考，不代表生产环境的绝对性能。',
          )
        }}
      </p>
    </div>
  </section>
</template>

<style scoped>
.rg-bench {
  padding: 92px 0 88px;
  border-top: 1px solid var(--rg-line);
  border-bottom: 1px solid var(--rg-line);
  background: var(--rg-bg-alt);
  scroll-margin-top: 64px;
}

.bench-controls {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 10px 14px;
  margin-top: 18px;
}

.bench-seg {
  display: inline-flex;
  padding: 3px;
  border: 1px solid var(--rg-line);
  border-radius: 10px;
  background: var(--rg-surface);
}

.bench-seg button {
  height: 28px;
  padding: 0 12px;
  border: 0;
  border-radius: 7px;
  background: transparent;
  color: var(--rg-muted);
  font-family: inherit;
  font-size: 12px;
  font-weight: 600;
  cursor: pointer;
  transition:
    background-color 0.16s ease,
    color 0.16s ease;
}

.bench-seg button:hover {
  color: var(--rg-ink);
}

.bench-seg button.is-active {
  background: var(--rg-ink);
  color: var(--rg-bg);
}

.bench-controls__meta {
  color: var(--rg-faint);
  font-family: var(--rg-font-mono);
  font-size: 10.5px;
}

/* Headline facts */
.bench-facts {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 12px;
  margin-top: 40px;
}

.bench-fact {
  display: flex;
  flex-direction: column;
  min-width: 0;
  padding: 18px 18px 17px;
  border: 1px solid var(--rg-line);
  border-radius: 14px;
  background: var(--rg-surface);
}

.bench-fact__label {
  color: var(--rg-muted);
  font-size: 11.5px;
  font-weight: 550;
}

.bench-fact__value {
  margin-top: 12px;
  color: var(--rg-ink);
  font-family: var(--rg-font-mono);
  font-size: clamp(1.45rem, 2.2vw, 1.85rem);
  font-weight: 650;
  letter-spacing: -0.045em;
  line-height: 1.1;
  white-space: nowrap;
}

.bench-fact__value small {
  color: var(--rg-muted);
  font-size: 11px;
  font-weight: 500;
  letter-spacing: 0;
}

.bench-fact__note {
  margin-top: 7px;
  overflow: hidden;
  color: var(--rg-faint);
  font-size: 11px;
  line-height: 1.45;
  text-overflow: ellipsis;
}

.bench-fact--accent {
  border-color: transparent;
  background:
    radial-gradient(120% 150% at 100% 0%, rgb(255 255 255 / 20%), transparent 55%),
    var(--rg-accent);
  box-shadow: 0 16px 30px -20px rgb(230 80 18 / 70%);
}

.bench-fact--accent .bench-fact__label,
.bench-fact--accent .bench-fact__note,
.bench-fact--accent .bench-fact__value small {
  color: rgb(255 255 255 / 78%);
}

.bench-fact--accent .bench-fact__value {
  color: #fff;
}

/* Metric cards */
.bench-metrics {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 12px;
  margin-top: 12px;
}

.bench-card {
  min-width: 0;
  padding: 18px 18px 16px;
  border: 1px solid var(--rg-line);
  border-radius: 14px;
  background: var(--rg-surface);
}

.bench-card__head {
  margin-bottom: 16px;
}

.bench-card__head h3 {
  margin: 0;
  color: var(--rg-ink);
  font-size: 13.5px;
  font-weight: 660;
  letter-spacing: -0.01em;
  line-height: 1.35;
}

.bench-card__head span {
  display: block;
  margin-top: 3px;
  color: var(--rg-faint);
  font-size: 11.5px;
  line-height: 1.45;
}

.bench-bars {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.bench-bar {
  display: grid;
  grid-template-columns: 108px minmax(40px, 1fr) 60px;
  align-items: center;
  gap: 8px;
  font-size: 11.5px;
}

.bench-bar__label {
  display: flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  color: var(--rg-text);
}

.bench-bar__label > i {
  flex: none;
  width: 6px;
  height: 6px;
  border-radius: 50%;
}

.bench-bar__name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.bench-bar__label em {
  flex: none;
  padding: 1px 4px;
  border-radius: 4px;
  background: var(--rg-accent-soft);
  color: var(--rg-accent-text);
  font-family: var(--rg-font-mono);
  font-size: 8px;
  font-style: normal;
  font-weight: 600;
  line-height: 1.4;
}

.bench-bar__track {
  display: block;
  height: 6px;
  overflow: hidden;
  border-radius: 999px;
  background: var(--rg-track);
}

.bench-bar__fill {
  display: block;
  height: 100%;
  border-radius: 999px;
  opacity: 0.9;
  transition: width 0.25s ease;
}

.bench-bar__value {
  color: var(--rg-ink);
  font-family: var(--rg-font-mono);
  font-size: 10.5px;
  font-variant-numeric: tabular-nums;
  text-align: right;
  white-space: nowrap;
}

.bench-bar__value small {
  margin-left: 2px;
  color: var(--rg-faint);
  font-size: 8.5px;
}

.bench-empty {
  margin: 24px 0 0;
  color: var(--rg-muted);
  font-size: 13px;
}

/* Expandable tables */
.bench-details {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 12px;
  margin-top: 12px;
}

.bench-detail {
  border: 1px solid var(--rg-line);
  border-radius: 14px;
  background: var(--rg-surface);
}

.bench-detail summary {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 14px 18px;
  border-radius: 14px;
  cursor: pointer;
  list-style: none;
}

.bench-detail summary::-webkit-details-marker {
  display: none;
}

.bench-detail summary:hover {
  background: var(--rg-hover);
}

.bench-detail summary:focus-visible {
  outline: 2px solid var(--rg-accent);
  outline-offset: 2px;
}

.bench-detail summary span {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}

.bench-detail summary b {
  color: var(--rg-ink);
  font-size: 13px;
  font-weight: 640;
}

.bench-detail summary small {
  color: var(--rg-faint);
  font-size: 11px;
  line-height: 1.4;
}

.bench-detail summary :deep(.rg-icon) {
  flex: none;
  color: var(--rg-muted);
  transition: transform 0.18s ease;
}

.bench-detail[open] summary {
  border-bottom: 1px solid var(--rg-line);
  border-radius: 14px 14px 0 0;
}

.bench-detail[open] summary :deep(.rg-icon) {
  transform: rotate(180deg);
}

.bench-table-wrap {
  padding: 6px 10px 10px;
  overflow-x: auto;
}

.bench-table-wrap table {
  display: table;
  width: 100%;
  border-collapse: collapse;
  font-size: 11.5px;
}

.bench-table-wrap th,
.bench-table-wrap td {
  padding: 8px 8px;
  border-bottom: 1px solid var(--rg-line-soft);
  text-align: left;
  white-space: nowrap;
}

.bench-table-wrap th {
  color: var(--rg-faint);
  font-family: var(--rg-font-mono);
  font-size: 9.5px;
  font-weight: 500;
  letter-spacing: 0.02em;
}

.bench-table-wrap tbody tr:last-child td {
  border-bottom: 0;
}

.bench-table-wrap td {
  color: var(--rg-text);
  font-family: var(--rg-font-mono);
  font-size: 10.5px;
  font-variant-numeric: tabular-nums;
}

.bench-table-wrap .is-num {
  text-align: right;
}

.bench-table-wrap td > i {
  display: inline-block;
  width: 6px;
  height: 6px;
  margin-right: 5px;
  border-radius: 50%;
  vertical-align: 1px;
}

.bench-table-engine {
  color: var(--rg-ink);
  font-family: var(--rg-font-sans);
  font-size: 11.5px;
  font-weight: 600;
}

.bench-table-version {
  margin-left: 5px;
  color: var(--rg-faint);
  font-size: 9px;
}

.bench-sizes {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 14px 18px 16px;
}

.bench-size {
  display: grid;
  grid-template-columns: 128px minmax(40px, 1fr) 62px;
  align-items: center;
  gap: 10px;
  color: var(--rg-text);
  font-size: 11.5px;
  text-decoration: none;
}

.bench-size:hover {
  color: var(--rg-ink);
  text-decoration: none;
}

.bench-size__label {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.bench-size__track {
  display: block;
  height: 6px;
  overflow: hidden;
  border-radius: 999px;
  background: var(--rg-track);
}

.bench-size__fill {
  display: block;
  height: 100%;
  border-radius: 999px;
  background: var(--rg-accent);
  opacity: 0.85;
}

.bench-size:hover .bench-size__fill {
  opacity: 1;
}

.bench-size__value {
  color: var(--rg-muted);
  font-family: var(--rg-font-mono);
  font-size: 10px;
  text-align: right;
}

/* Environment card */
.bench-env {
  display: grid;
  grid-template-columns: repeat(5, minmax(0, 1fr));
  gap: 18px 22px;
  margin-top: 12px;
  padding: 18px 20px;
  border: 1px solid var(--rg-line);
  border-radius: 14px;
  background: var(--rg-surface);
}

.bench-env__item {
  min-width: 0;
}

.bench-env__label {
  display: block;
  margin-bottom: 5px;
  color: var(--rg-faint);
  font-family: var(--rg-font-mono);
  font-size: 9px;
  font-weight: 500;
  letter-spacing: 0.08em;
  text-transform: uppercase;
}

.bench-env__value {
  display: block;
  color: var(--rg-muted);
  font-size: 11.5px;
  line-height: 1.55;
  overflow-wrap: anywhere;
}

.bench-footnote {
  margin: 16px 0 0;
  color: var(--rg-faint);
  font-size: 11px;
  line-height: 1.65;
}

@media (max-width: 1120px) {
  .bench-metrics {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }

  .bench-facts {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }

  .bench-env {
    grid-template-columns: repeat(3, minmax(0, 1fr));
  }
}

@media (max-width: 900px) {
  .rg-bench {
    padding: 72px 0 68px;
  }

  .bench-details {
    grid-template-columns: minmax(0, 1fr);
  }
}

@media (max-width: 680px) {
  .rg-bench {
    padding: 56px 0 52px;
  }

  .bench-facts,
  .bench-metrics {
    grid-template-columns: minmax(0, 1fr);
    margin-top: 28px;
  }

  .bench-metrics {
    margin-top: 12px;
  }

  .bench-env {
    grid-template-columns: minmax(0, 1fr);
    gap: 14px;
  }

  .bench-bar {
    grid-template-columns: 100px minmax(40px, 1fr) 58px;
  }

  .bench-size {
    grid-template-columns: 108px minmax(40px, 1fr) 56px;
  }
}

@media (prefers-reduced-motion: reduce) {
  .bench-bar__fill,
  .bench-seg button,
  .bench-detail summary :deep(.rg-icon) {
    transition: none;
  }
}
</style>
