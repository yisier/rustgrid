// Shared navigation data for the site chrome, docs sidebar and home page.
// Page titles themselves still come from each markdown file's H1; these labels stay short so
// the sidebar and guide cards line up in both languages.

export type Locale = 'en' | 'zh'

export type GuideGroupId = 'start' | 'data' | 'operations' | 'objects' | 'reference'

export interface GuideLink {
  text: string
  link: string
}

export interface GuideGroup {
  id: GuideGroupId
  text: string
  items: GuideLink[]
}

export const GUIDE_GROUPS: Record<Locale, GuideGroup[]> = {
  en: [
    {
      id: 'start',
      text: 'Getting Started',
      items: [
        { text: 'Install & first launch', link: '/guide/install.html' },
        { text: 'The main window', link: '/guide/workspace.html' },
        { text: 'Connections', link: '/guide/connections.html' },
      ],
    },
    {
      id: 'data',
      text: 'Data',
      items: [
        { text: 'Tables & data grid', link: '/guide/tables.html' },
        { text: 'Table designer', link: '/guide/table-designer.html' },
        { text: 'Queries', link: '/guide/queries.html' },
        { text: 'Import & export', link: '/guide/import-export.html' },
        { text: 'Redis', link: '/guide/redis.html' },
      ],
    },
    {
      id: 'operations',
      text: 'Operations',
      items: [
        { text: 'Backup & restore', link: '/guide/backup.html' },
        { text: 'Sync', link: '/guide/sync.html' },
      ],
    },
    {
      id: 'objects',
      text: 'Objects',
      items: [
        { text: 'Views', link: '/guide/views.html' },
        { text: 'Functions & procedures', link: '/guide/functions.html' },
        { text: 'Users & privileges', link: '/guide/users.html' },
        { text: 'Extensions', link: '/guide/extensions.html' },
      ],
    },
    {
      id: 'reference',
      text: 'Reference',
      items: [
        { text: 'Supported engines', link: '/guide/engines.html' },
        { text: 'Settings', link: '/guide/settings.html' },
        { text: 'Keyboard shortcuts', link: '/guide/shortcuts.html' },
        { text: 'FAQ', link: '/guide/faq.html' },
      ],
    },
  ],
  zh: [
    {
      id: 'start',
      text: '开始使用',
      items: [
        { text: '安装与首次启动', link: '/zh/guide/install.html' },
        { text: '主界面', link: '/zh/guide/workspace.html' },
        { text: '连接', link: '/zh/guide/connections.html' },
      ],
    },
    {
      id: 'data',
      text: '数据',
      items: [
        { text: '表与数据网格', link: '/zh/guide/tables.html' },
        { text: '表设计器', link: '/zh/guide/table-designer.html' },
        { text: '查询', link: '/zh/guide/queries.html' },
        { text: '导入与导出', link: '/zh/guide/import-export.html' },
        { text: 'Redis', link: '/zh/guide/redis.html' },
      ],
    },
    {
      id: 'operations',
      text: '运维',
      items: [
        { text: '备份与还原', link: '/zh/guide/backup.html' },
        { text: '同步', link: '/zh/guide/sync.html' },
      ],
    },
    {
      id: 'objects',
      text: '对象',
      items: [
        { text: '视图', link: '/zh/guide/views.html' },
        { text: '函数与存储过程', link: '/zh/guide/functions.html' },
        { text: '用户与权限', link: '/zh/guide/users.html' },
        { text: '扩展（PostgreSQL）', link: '/zh/guide/extensions.html' },
      ],
    },
    {
      id: 'reference',
      text: '参考',
      items: [
        { text: '支持的引擎', link: '/zh/guide/engines.html' },
        { text: '设置', link: '/zh/guide/settings.html' },
        { text: '快捷键', link: '/zh/guide/shortcuts.html' },
        { text: '常见问题', link: '/zh/guide/faq.html' },
      ],
    },
  ],
}

export const GUIDE_DESCRIPTIONS: Record<Locale, Record<GuideGroupId, string>> = {
  en: {
    start: 'Install, learn the window layout and make your first connection.',
    data: 'Grids, table structure, SQL queries and moving data in and out.',
    operations: 'Single-file backups and a diff you can preview before writing.',
    objects: 'Views, routines, accounts and PostgreSQL extensions.',
    reference: 'Engine versions, every setting, the built-in shortcuts and answers to common questions.',
  },
  zh: {
    start: '安装、认识主窗口，并建立第一条数据库连接。',
    data: '数据网格、表结构、SQL 查询，以及数据的导入与导出。',
    operations: '单文件备份，以及写入前可逐项预览的表级同步。',
    objects: '视图、存储过程、账户权限与 PostgreSQL 扩展。',
    reference: '引擎版本、全部设置项、内置快捷键与常见问题解答。',
  },
}

export const GUIDE_CARD_DESCRIPTIONS: Record<Locale, Record<GuideGroupId, string>> = {
  en: {
    start: 'Unpack the single executable and connect in under a minute.',
    data: 'Everything for day-to-day table and query work.',
    operations: 'The two operations you want to get right.',
    objects: 'Schema objects and the people who use them.',
    reference: 'Versions, options and shortcuts at a glance.',
  },
  zh: {
    start: '解压即用，一分钟内连上第一个数据库。',
    data: '日常处理表数据与编写 SQL 所需的全部功能。',
    operations: '两个值得先读清楚再执行的操作。',
    objects: '数据库对象，以及使用它们的人。',
    reference: '版本范围、选项说明与快捷键速查。',
  },
}

export interface EngineBadge {
  name: string
  version: string
  color: string
}

/** Native drivers plus the generic ODBC bridge, in the order the docs introduce them. */
export const SUPPORTED_ENGINES: EngineBadge[] = [
  { name: 'MySQL', version: '5.1+', color: '#0ea5b7' },
  { name: 'MariaDB', version: '10.0+', color: '#b7791f' },
  { name: 'PostgreSQL', version: '9.3+', color: '#3b6cff' },
  { name: 'SQL Server', version: '2008 R2+', color: '#d9531e' },
  { name: 'Oracle', version: '19c+', color: '#e5484d' },
  { name: 'SQLite', version: '3.x', color: '#64748b' },
  { name: 'ClickHouse', version: '23.9+', color: '#d9a400' },
  { name: 'Redis', version: '2.8+', color: '#dc382d' },
  { name: 'MongoDB', version: '3.6+', color: '#16a34a' },
  { name: 'ODBC', version: 'generic', color: '#6b7280' },
]

/** Normalise a route or sidebar link for comparing against the current route path. */
export function normalizePath(path: string): string {
  const decoded = decodeURI(path).replace(/\/index\.html$/, '/')
  const trimmed = decoded.replace(/\/+$/, '')
  return trimmed || '/'
}
