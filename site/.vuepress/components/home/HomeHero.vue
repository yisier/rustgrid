<script setup lang="ts">
import { computed } from 'vue'
import { RouteLink, useRoute } from 'vuepress/client'
import DownloadMenu from '../DownloadMenu.vue'
import RgIcon from '../RgIcon.vue'
import releases from '../../data/releases.json'
import tablesZh from '../../../zh/guide/assets/zh/tables.png'
import tablesEn from '../../../guide/assets/en/tables.png'

const route = useRoute()
const zh = computed(() => route.path === '/zh' || route.path.startsWith('/zh/'))

const version = releases.version
const runtime = releases.runtime ?? { installed_mb: 12, startup_ms: 441, idle_memory_mb: 90.6 }

const windowsArchiveMb = computed(() => {
  const asset = (releases.assets ?? []).find((item) => item.file.includes('windows-x64'))
  return asset ? (asset.bytes / 1_000_000).toFixed(1) : '11.8'
})

const guideLink = computed(() => (zh.value ? '/zh/guide/install.html' : '/guide/install.html'))

const screenshot = computed(() => (zh.value ? tablesZh : tablesEn))

const platforms = computed(() =>
  zh.value
    ? ['Windows 10 / 11', 'macOS 13+', 'Linux x64 / ARM64']
    : ['Windows 10 / 11', 'macOS 13+', 'Linux x64 / ARM64'],
)

const metrics = computed(() => [
  {
    value: `~${windowsArchiveMb.value}`,
    unit: 'MB',
    label: zh.value ? 'Windows x64 压缩包' : 'Windows x64 archive',
  },
  {
    value: String(Math.round(runtime.startup_ms)),
    unit: 'ms',
    label: zh.value ? '冷启动到窗口出现' : 'Cold start to first window',
  },
  {
    value: runtime.idle_memory_mb ? String(runtime.idle_memory_mb) : '90.6',
    unit: 'MB',
    label: zh.value ? '空闲内存占用' : 'Idle memory footprint',
  },
  {
    value: '9 + 1',
    unit: '',
    label: zh.value ? '原生引擎 + 通用 ODBC' : 'Native engines + generic ODBC',
  },
])
</script>

<template>
  <section class="rg-hero">
    <div class="rg-hero__bg" aria-hidden="true" />
    <div class="rg-hero__inner rg-container">
      <div class="rg-hero__copy">
        <div class="rg-hero__overline">
          <span class="rg-pill">
            <span class="rg-pill__dot" />
            {{ zh ? '开源 · Apache-2.0' : 'Open source · Apache-2.0' }}
          </span>
          <span class="rg-hero__version">v{{ version }} · Rust + GPUI</span>
        </div>

        <h1 class="rg-hero__title">
          <template v-if="zh">
            数据库管理，<br />
            <span class="rg-hero__accent">回到原生桌面。</span>
          </template>
          <template v-else>
            Database work,<br />
            <span class="rg-hero__accent">native by design.</span>
          </template>
        </h1>

        <p class="rg-hero__lede">
          {{
            zh
              ? 'RustGrid 是用 Rust 与 GPUI 构建的原生数据库客户端。沿用 Navicat 的布局与操作习惯，没有 Electron，也没有运行时——一个可执行文件，连接九种数据库引擎。'
              : 'RustGrid is a native database client built with Rust and GPUI. It keeps the layout and shortcuts you already know from Navicat, ships without Electron or a runtime, and connects to nine database engines in one ~10 MB executable.'
          }}
        </p>

        <div class="rg-hero__actions">
          <DownloadMenu />
          <RouteLink class="rg-btn rg-btn--secondary rg-btn--lg" :to="guideLink">
            {{ zh ? '阅读指南' : 'Read the guide' }}
            <RgIcon name="arrow-right" :size="16" />
          </RouteLink>
        </div>

        <ul class="rg-hero__platforms" :aria-label="zh ? '支持平台' : 'Supported platforms'">
          <li v-for="platform in platforms" :key="platform">{{ platform }}</li>
        </ul>
      </div>

      <div class="rg-hero__visual">
        <div class="rg-hero__visual-glow" aria-hidden="true" />
        <div class="rg-app-frame">
          <div class="rg-app-frame__bar">
            <span class="rg-app-frame__dots" aria-hidden="true"><i /><i /><i /></span>
            <span class="rg-app-frame__title">RustGrid — {{ zh ? '主窗口' : 'main window' }}</span>
            <span class="rg-app-frame__version">v{{ version }}</span>
          </div>
          <div class="rg-app-frame__screen">
            <img
              :src="screenshot"
              :alt="
                zh
                  ? 'RustGrid 主窗口：连接树、表对象与分页数据网格'
                  : 'The RustGrid main window with the connection tree, table list and paged data grid'
              "
              width="1580"
              height="988"
              fetchpriority="high"
            />
          </div>
        </div>

        <div class="rg-float rg-float--speed">
          <span class="rg-float__label">FIRST PAGE · 10M ROWS</span>
          <span class="rg-float__value">2.81 <small>ms</small></span>
        </div>

        <div class="rg-float rg-float--status">
          <span class="rg-float__live" aria-hidden="true" />
          <span>{{ zh ? '已连接 · MySQL 8.4' : 'Connected · MySQL 8.4' }}</span>
        </div>
      </div>
    </div>

    <div class="rg-container">
      <div class="rg-hero__metrics">
        <div v-for="(metric, index) in metrics" :key="metric.label" class="rg-metric">
          <span class="rg-metric__index" aria-hidden="true">0{{ index + 1 }}</span>
          <span class="rg-metric__value">
            {{ metric.value }}<small v-if="metric.unit"> {{ metric.unit }}</small>
          </span>
          <span class="rg-metric__label">{{ metric.label }}</span>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped>
.rg-hero {
  position: relative;
  border-bottom: 1px solid var(--rg-line);
  background: var(--rg-bg);
}

.rg-hero__bg {
  position: absolute;
  inset: 0;
  overflow: hidden;
  pointer-events: none;
}

.rg-hero__bg::before {
  content: '';
  position: absolute;
  inset: 0;
  background-image:
    linear-gradient(var(--rg-grid-line) 1px, transparent 1px),
    linear-gradient(90deg, var(--rg-grid-line) 1px, transparent 1px);
  background-size: 56px 56px;
  -webkit-mask-image: radial-gradient(ellipse 82% 76% at 63% 30%, #000 18%, transparent 76%);
  mask-image: radial-gradient(ellipse 82% 76% at 63% 30%, #000 18%, transparent 76%);
}

.rg-hero__bg::after {
  content: '';
  position: absolute;
  top: -240px;
  right: -140px;
  width: 760px;
  height: 760px;
  border-radius: 50%;
  background: radial-gradient(circle, var(--rg-hero-glow) 0%, transparent 64%);
}

.rg-hero__inner {
  position: relative;
  z-index: 3;
  display: grid;
  grid-template-columns: minmax(0, 0.92fr) minmax(0, 1.08fr);
  gap: 56px;
  align-items: center;
  padding-top: 68px;
  padding-bottom: 62px;
}

.rg-hero__overline {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 12px;
  margin-bottom: 24px;
}

.rg-hero__version {
  color: var(--rg-faint);
  font-family: var(--rg-font-mono);
  font-size: 11px;
  letter-spacing: 0.02em;
}

.rg-hero__title {
  margin: 0;
  color: var(--rg-ink);
  font-size: clamp(2.7rem, 4.35vw, 4.05rem);
  font-weight: 760;
  letter-spacing: -0.045em;
  line-height: 1.09;
  text-wrap: balance;
}

.rg-hero__accent {
  display: inline-block;
  background: linear-gradient(100deg, var(--rg-accent-text) 5%, var(--rg-accent-warm) 92%);
  -webkit-background-clip: text;
  background-clip: text;
  color: transparent;
  -webkit-text-fill-color: transparent;
  padding-bottom: 0.06em;
}

.rg-hero__lede {
  max-width: 500px;
  margin: 24px 0 30px;
  color: var(--rg-muted);
  font-size: 16px;
  line-height: 1.78;
  text-wrap: pretty;
}

.rg-hero__actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 12px;
}

.rg-hero__platforms {
  display: flex;
  flex-wrap: wrap;
  gap: 0;
  margin: 22px 0 0;
  padding: 0;
  color: var(--rg-faint);
  font-family: var(--rg-font-mono);
  font-size: 10.5px;
  letter-spacing: 0.01em;
  list-style: none;
}

.rg-hero__platforms li {
  display: inline-flex;
  align-items: center;
}

.rg-hero__platforms li + li::before {
  content: '/';
  margin: 0 8px;
  color: var(--rg-line-strong);
}

/* Product window */
.rg-hero__visual {
  position: relative;
  z-index: 1;
  width: 100%;
  max-width: 650px;
  margin-left: auto;
  padding: 18px 8px 26px 22px;
}

.rg-hero__visual-glow {
  position: absolute;
  inset: 14% 4% 6% 8%;
  border-radius: 40px;
  background: linear-gradient(135deg, rgb(230 80 18 / 42%), rgb(47 107 255 / 20%));
  filter: blur(54px);
  opacity: 0.55;
  pointer-events: none;
}

.rg-app-frame {
  position: relative;
  z-index: 1;
  overflow: hidden;
  border: 1px solid rgb(255 255 255 / 12%);
  border-radius: 16px;
  background: #15171b;
  box-shadow:
    0 0 0 1px rgb(0 0 0 / 25%),
    0 34px 70px -28px rgb(23 15 8 / 55%),
    0 8px 22px -10px rgb(23 15 8 / 28%);
  transition:
    transform 0.35s cubic-bezier(0.22, 1, 0.36, 1),
    box-shadow 0.35s ease;
}

.rg-hero__visual:hover .rg-app-frame {
  transform: translateY(-4px);
  box-shadow:
    0 0 0 1px rgb(0 0 0 / 25%),
    0 42px 80px -28px rgb(23 15 8 / 58%),
    0 10px 24px -10px rgb(23 15 8 / 28%);
}

.rg-app-frame__bar {
  display: flex;
  align-items: center;
  gap: 10px;
  height: 38px;
  padding: 0 13px;
  border-bottom: 1px solid rgb(255 255 255 / 8%);
  background: #181a1f;
  color: #a5a19a;
}

.rg-app-frame__dots {
  display: inline-flex;
  flex: none;
  gap: 6px;
}

.rg-app-frame__dots i {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: #3a3e47;
}

.rg-app-frame__dots i:nth-child(1) {
  background: #ff5f57;
}

.rg-app-frame__dots i:nth-child(2) {
  background: #febc2e;
}

.rg-app-frame__dots i:nth-child(3) {
  background: #28c840;
}

.rg-app-frame__title {
  flex: 1;
  overflow: hidden;
  font-size: 11px;
  font-weight: 500;
  letter-spacing: 0.01em;
  text-align: center;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.rg-app-frame__version {
  flex: none;
  padding: 1px 6px;
  border: 1px solid rgb(255 255 255 / 10%);
  border-radius: 999px;
  color: #8e8a83;
  font-family: var(--rg-font-mono);
  font-size: 9.5px;
}

.rg-app-frame__screen {
  background: #fff;
}

.rg-app-frame__screen img {
  display: block;
  width: 100%;
  height: auto;
  aspect-ratio: 1580 / 988;
  object-fit: cover;
}

.rg-float {
  position: absolute;
  z-index: 2;
  border: 1px solid var(--rg-line);
  background: var(--rg-surface);
  box-shadow: var(--rg-shadow-lg);
}

.rg-float--speed {
  top: 44px;
  left: -10px;
  display: flex;
  flex-direction: column;
  gap: 3px;
  padding: 10px 13px 11px;
  border-radius: 12px;
}

.rg-float__label {
  color: var(--rg-faint);
  font-family: var(--rg-font-mono);
  font-size: 8.5px;
  font-weight: 600;
  letter-spacing: 0.08em;
}

.rg-float__value {
  color: var(--rg-ink);
  font-family: var(--rg-font-mono);
  font-size: 20px;
  font-weight: 700;
  letter-spacing: -0.04em;
  line-height: 1.1;
}

.rg-float__value small {
  color: var(--rg-muted);
  font-size: 10px;
  font-weight: 500;
  letter-spacing: 0;
}

.rg-float--status {
  right: -8px;
  bottom: 6px;
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 9px 13px;
  border-radius: 11px;
  color: var(--rg-ink);
  font-size: 12px;
  font-weight: 600;
  letter-spacing: -0.005em;
}

.rg-float__live {
  position: relative;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: #22c55e;
  box-shadow: 0 0 0 3px rgb(34 197 94 / 18%);
}

/* Metrics strip */
.rg-hero__metrics {
  position: relative;
  z-index: 2;
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  border-top: 1px solid var(--rg-line);
}

.rg-metric {
  position: relative;
  display: flex;
  flex-direction: column;
  gap: 3px;
  padding: 22px 26px 24px 0;
}

.rg-metric + .rg-metric {
  padding-left: 28px;
  border-left: 1px solid var(--rg-line);
}

.rg-metric__index {
  position: absolute;
  top: 24px;
  right: 18px;
  color: var(--rg-faint);
  font-family: var(--rg-font-mono);
  font-size: 9.5px;
  opacity: 0.75;
}

.rg-metric__value {
  color: var(--rg-ink);
  font-family: var(--rg-font-mono);
  font-size: 25px;
  font-weight: 650;
  letter-spacing: -0.045em;
  line-height: 1.15;
}

.rg-metric__value small {
  color: var(--rg-muted);
  font-size: 11px;
  font-weight: 500;
  letter-spacing: 0;
}

.rg-metric__label {
  color: var(--rg-muted);
  font-size: 12px;
  line-height: 1.45;
}

@media (max-width: 1080px) {
  .rg-hero__inner {
    grid-template-columns: minmax(0, 1fr);
    gap: 46px;
    padding-top: 52px;
    padding-bottom: 48px;
  }

  .rg-hero__copy {
    max-width: 680px;
  }

  .rg-hero__visual {
    max-width: 720px;
    margin: 0 auto;
    padding: 10px 12px 26px 20px;
  }

  .rg-float--speed {
    left: -4px;
  }

  .rg-float--status {
    right: 0;
  }
}

@media (max-width: 760px) {
  .rg-hero__inner {
    gap: 36px;
    padding-top: 40px;
    padding-bottom: 38px;
  }

  .rg-hero__title {
    font-size: clamp(2.35rem, 9.2vw, 3.2rem);
  }

  .rg-hero__lede {
    font-size: 15px;
    margin: 20px 0 26px;
  }

  .rg-hero__metrics {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }

  .rg-metric {
    padding: 18px 16px 18px 0;
  }

  .rg-metric + .rg-metric {
    padding-left: 0;
    border-left: 0;
  }

  .rg-metric:nth-child(even) {
    padding-left: 18px;
    border-left: 1px solid var(--rg-line);
  }

  .rg-metric:nth-child(n + 3) {
    border-top: 1px solid var(--rg-line);
  }

  .rg-metric__index {
    display: none;
  }

  .rg-metric__value {
    font-size: 22px;
  }
}

@media (max-width: 560px) {
  .rg-hero__actions {
    flex-direction: column;
    align-items: stretch;
  }

  .rg-hero__actions :deep(.rg-btn) {
    width: 100%;
  }

  .rg-hero__visual {
    padding: 4px 0 30px;
  }

  .rg-app-frame {
    border-radius: 12px;
  }

  .rg-app-frame__bar {
    height: 32px;
  }

  .rg-app-frame__title {
    font-size: 10px;
  }

  .rg-float--speed {
    top: 40px;
    left: 8px;
    padding: 8px 10px;
  }

  .rg-float__value {
    font-size: 17px;
  }

  .rg-float--status {
    right: 8px;
    bottom: 4px;
    font-size: 11px;
    padding: 7px 10px;
  }
}

@media (prefers-reduced-motion: reduce) {
  .rg-app-frame,
  .rg-hero__visual:hover .rg-app-frame {
    transition: none;
    transform: none;
  }
}
</style>
