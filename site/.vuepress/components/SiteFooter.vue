<script setup lang="ts">
import { computed } from 'vue'
import { useRoute, withBase } from 'vuepress/client'
import RgIcon from './RgIcon.vue'

withDefaults(defineProps<{ compact?: boolean }>(), { compact: false })

const route = useRoute()
const zh = computed(() => route.path === '/zh' || route.path.startsWith('/zh/'))

const repoUrl = 'https://github.com/yisier/rustgrid'
const releasesUrl = `${repoUrl}/releases`
const issuesUrl = `${repoUrl}/issues`
const licenseUrl = `${repoUrl}/blob/main/LICENSE`

const docLinks = computed(() => [
  {
    label: zh.value ? '安装与首次启动' : 'Install',
    href: withBase(zh.value ? '/zh/guide/install.html' : '/guide/install.html'),
  },
  {
    label: zh.value ? '表与数据网格' : 'Tables & data grid',
    href: withBase(zh.value ? '/zh/guide/tables.html' : '/guide/tables.html'),
  },
  {
    label: zh.value ? '查询' : 'Queries',
    href: withBase(zh.value ? '/zh/guide/queries.html' : '/guide/queries.html'),
  },
  {
    label: zh.value ? '备份与还原' : 'Backup & restore',
    href: withBase(zh.value ? '/zh/guide/backup.html' : '/guide/backup.html'),
  },
  {
    label: zh.value ? '快捷键' : 'Shortcuts',
    href: withBase(zh.value ? '/zh/guide/shortcuts.html' : '/guide/shortcuts.html'),
  },
])
</script>

<template>
  <footer v-if="compact" class="rg-docs-footer">
    <span>Apache-2.0 · © 2026 yisier</span>
    <span class="rg-docs-footer__links">
      <a :href="repoUrl" target="_blank" rel="noopener noreferrer">GitHub</a>
      <a :href="releasesUrl" target="_blank" rel="noopener noreferrer">{{ zh ? '版本发布' : 'Releases' }}</a>
      <a :href="issuesUrl" target="_blank" rel="noopener noreferrer">{{ zh ? '报告问题' : 'Issues' }}</a>
    </span>
  </footer>

  <footer v-else class="rg-footer">
    <div class="rg-footer__inner">
      <div class="rg-footer__top">
        <div class="rg-footer__brand">
          <a class="rg-footer__brand-row" :href="withBase(zh ? '/zh/' : '/')">
            <img :src="withBase('/images/logo.png')" alt="" width="34" height="34" />
            <span>RustGrid</span>
          </a>
          <p>
            {{
              zh
                ? '用 Rust + GPUI 编写的原生数据库工作台。一个可执行文件，处理九种数据库引擎和通用 ODBC 连接。'
                : 'A native database workspace written in Rust + GPUI. One executable for nine database engines and generic ODBC.'
            }}
          </p>
          <div class="rg-footer__badges">
            <span>Apache-2.0</span>
            <span>Rust + GPUI</span>
            <span>{{ zh ? '约 10 MB' : '~10 MB' }}</span>
          </div>
        </div>

        <div class="rg-footer__col">
          <h4>{{ zh ? '文档' : 'Documentation' }}</h4>
          <a v-for="link in docLinks" :key="link.href" :href="link.href">{{ link.label }}</a>
        </div>

        <div class="rg-footer__col">
          <h4>{{ zh ? '项目' : 'Project' }}</h4>
          <a :href="repoUrl" target="_blank" rel="noopener noreferrer">GitHub <RgIcon name="arrow-up-right" :size="13" /></a>
          <a :href="releasesUrl" target="_blank" rel="noopener noreferrer">{{ zh ? '版本发布' : 'Releases' }} <RgIcon name="arrow-up-right" :size="13" /></a>
          <a :href="issuesUrl" target="_blank" rel="noopener noreferrer">{{ zh ? '问题反馈' : 'Issues' }} <RgIcon name="arrow-up-right" :size="13" /></a>
          <a :href="licenseUrl" target="_blank" rel="noopener noreferrer">Apache-2.0 <RgIcon name="arrow-up-right" :size="13" /></a>
        </div>
      </div>

      <div class="rg-footer__bottom">
        <span>© 2026 yisier · Apache-2.0</span>
        <span class="rg-footer__mono">{{ zh ? '原生桌面 · 离线可用 · 单文件分发' : 'Native desktop · offline-first · single binary' }}</span>
      </div>
    </div>
  </footer>
</template>

<style scoped>
.rg-footer {
  --footer-bg: #111214;
  --footer-text: #f4f1ec;
  --footer-muted: #9e9a93;
  --footer-line: rgb(255 255 255 / 10%);
  border-top: 1px solid var(--footer-line);
  background:
    linear-gradient(rgb(255 255 255 / 3%) 1px, transparent 1px) 0 0 / 100% 64px,
    var(--footer-bg);
  color: var(--footer-text);
}

:global(html[data-theme='dark']) .rg-footer {
  --footer-bg: #090a0c;
}

.rg-footer__inner {
  width: 100%;
  max-width: var(--rg-container);
  margin: 0 auto;
  padding: 56px 24px 26px;
}

.rg-footer__top {
  display: grid;
  grid-template-columns: minmax(0, 1.7fr) minmax(0, 0.8fr) minmax(0, 0.8fr);
  gap: 56px;
}

.rg-footer__brand-row {
  display: inline-flex;
  align-items: center;
  gap: 10px;
  color: var(--footer-text);
  font-size: 18px;
  font-weight: 750;
  letter-spacing: -0.025em;
  text-decoration: none;
}

.rg-footer__brand-row:hover {
  color: var(--footer-text);
  text-decoration: none;
}

.rg-footer__brand-row img {
  width: 34px;
  height: 34px;
  border-radius: 9px;
}

.rg-footer__brand p {
  max-width: 430px;
  margin: 16px 0 18px;
  color: var(--footer-muted);
  font-size: 13px;
  line-height: 1.75;
}

.rg-footer__badges {
  display: flex;
  flex-wrap: wrap;
  gap: 7px;
}

.rg-footer__badges span {
  padding: 4px 9px;
  border: 1px solid var(--footer-line);
  border-radius: 999px;
  color: var(--footer-muted);
  font-family: var(--rg-font-mono);
  font-size: 10.5px;
}

.rg-footer__col h4 {
  margin: 4px 0 15px;
  color: var(--footer-text);
  font-family: var(--rg-font-mono);
  font-size: 10.5px;
  font-weight: 600;
  letter-spacing: 0.1em;
  text-transform: uppercase;
}

.rg-footer__col a {
  display: flex;
  align-items: center;
  gap: 4px;
  width: fit-content;
  padding: 5px 0;
  color: var(--footer-muted);
  font-size: 13px;
  line-height: 1.5;
  text-decoration: none;
  transition: color 0.15s ease;
}

.rg-footer__col a:hover {
  color: var(--footer-text);
  text-decoration: none;
}

.rg-footer__bottom {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  margin-top: 44px;
  padding-top: 20px;
  border-top: 1px solid var(--footer-line);
  color: var(--footer-muted);
  font-size: 11.5px;
}

.rg-footer__mono {
  font-family: var(--rg-font-mono);
  font-size: 10.5px;
  letter-spacing: 0.02em;
}

/* Compact footer inside documentation pages. */
.rg-docs-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  margin-top: 52px;
  padding-top: 22px;
  border-top: 1px solid var(--rg-line);
  color: var(--rg-faint);
  font-size: 12px;
}

.rg-docs-footer__links {
  display: flex;
  flex-wrap: wrap;
  gap: 16px;
}

.rg-docs-footer__links a {
  color: var(--rg-muted);
  text-decoration: none;
}

.rg-docs-footer__links a:hover {
  color: var(--rg-accent-text);
}

@media (max-width: 820px) {
  .rg-footer__top {
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    gap: 36px 24px;
  }

  .rg-footer__brand {
    grid-column: 1 / -1;
  }
}

@media (max-width: 560px) {
  .rg-footer__inner {
    padding-top: 44px;
  }

  .rg-footer__bottom,
  .rg-docs-footer {
    flex-direction: column;
    align-items: flex-start;
    gap: 10px;
  }
}
</style>
