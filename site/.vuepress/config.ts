import { defineUserConfig } from 'vuepress'
import { defaultTheme } from '@vuepress/theme-default'
import { viteBundler } from '@vuepress/bundler-vite'
import { docTopAdPlugin } from './markdown/docTopAd'
import { mediaPlugin } from './markdown/media'
import { GUIDE_GROUPS } from './data/navigation'
import type { Locale } from './data/navigation'
import { PLATFORM_ORDER, platformDownloadUrl, platformLabel } from './data/downloads'
import type { ReleaseSource } from './data/downloads'

const downloadItems = (source: ReleaseSource, chinese: boolean) =>
  PLATFORM_ORDER.map((platform) => ({
    text: platformLabel(platform, chinese),
    link: platformDownloadUrl(source, platform),
  }))

const sidebarFor = (locale: Locale) => {
  const groups = GUIDE_GROUPS[locale].map((group) => ({
    text: group.text,
    children: group.items.map((item) => ({ text: item.text, link: item.link })),
  }))
  return { [locale === 'zh' ? '/zh/guide/' : '/guide/']: groups }
}

export default defineUserConfig({
  base: '/',
  lang: 'en-US',
  title: 'RustGrid',
  description: 'A lightweight, native, Navicat-style database GUI written in Rust.',
  head: [
    ['link', { rel: 'icon', href: '/images/logo.png' }],
    ['meta', { name: 'theme-color', content: '#e65012' }],
    [
      'script',
      {},
      `(function () {
  try {
    var saved = window.localStorage.getItem('vuepress-color-scheme');
    var dark = saved === 'dark' || (!saved && window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches);
    document.documentElement.dataset.theme = dark ? 'dark' : 'light';
  } catch (error) {
    /* storage or matchMedia unavailable: fall back to the light theme */
  }
})();`,
    ],
    [
      'script',
      {},
      `(function () {
  try {
    var base = '/';
    var pages = [
      '',
      'index.html',
      'guide/install.html',
      'guide/workspace.html',
      'guide/connections.html',
      'guide/tables.html',
      'guide/table-designer.html',
      'guide/queries.html',
      'guide/import-export.html',
      'guide/redis.html',
      'guide/backup.html',
      'guide/sync.html',
      'guide/views.html',
      'guide/functions.html',
      'guide/users.html',
      'guide/extensions.html',
      'guide/engines.html',
      'guide/settings.html',
      'guide/shortcuts.html',
      'guide/faq.html'
    ];
    var path = window.location.pathname;
    if (path.indexOf(base) !== 0) return;
    var rel = path.slice(base.length);
    if (rel.indexOf('zh/') === 0 || pages.indexOf(rel) === -1) return;
    var saved = window.localStorage.getItem('rg-locale');
    if (saved === 'en') return;
    var prefersChinese = /^zh/i.test(window.navigator.language || '');
    if (saved === 'zh' || (!saved && prefersChinese)) {
      window.location.replace(base + 'zh/' + rel + window.location.search + window.location.hash);
    }
  } catch (error) {
    /* storage unavailable: keep the page as requested */
  }
})();`,
    ],
  ],

  locales: {
    '/': {
      lang: 'en-US',
      title: 'RustGrid',
      description: 'A lightweight, native, Navicat-style database GUI written in Rust.',
    },
    '/zh/': {
      lang: 'zh-CN',
      title: 'RustGrid',
      description: '用 Rust 编写的轻量原生数据库管理工具，操作习惯对齐 Navicat。',
    },
  },

  bundler: viteBundler(),

  extendsMarkdown: (md) => {
    md.use(docTopAdPlugin)
    md.use(mediaPlugin)
  },

  theme: defaultTheme({
    logo: '/images/logo.png',
    logoDark: '/images/logo.png',
    repo: 'yisier/rustgrid',
    docsDir: '.',
    sidebarDepth: 2,
    editLink: false,
    contributors: false,
    lastUpdated: false,
    colorMode: 'auto',
    colorModeSwitch: true,
    navbar: [
      { text: 'Guide', link: '/guide/install.html' },
      { text: 'Benchmark', link: '/#benchmark' },
      { text: 'Download', children: downloadItems('github', false) },
    ],
    sidebar: sidebarFor('en'),
    locales: {
      '/': {
        sidebarDepth: 2,
        selectLanguageName: 'English',
        selectLanguageText: 'Languages',
        navbar: [
          { text: 'Guide', link: '/guide/install.html' },
          { text: 'Benchmark', link: '/#benchmark' },
          { text: 'Download', children: downloadItems('github', false) },
        ],
        sidebar: sidebarFor('en'),
      },
      '/zh/': {
        sidebarDepth: 2,
        selectLanguageName: '简体中文',
        selectLanguageText: '选择语言',
        navbar: [
          { text: '指南', link: '/zh/guide/install.html' },
          { text: '性能报告', link: '/zh/#benchmark' },
          { text: '下载', children: downloadItems('cnb', true) },
        ],
        sidebar: sidebarFor('zh'),
      },
    },
  }),
})
