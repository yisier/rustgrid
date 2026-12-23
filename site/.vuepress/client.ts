import { defineClientConfig } from 'vuepress/client'
import BenchReport from './components/BenchReport.vue'
import DownloadMenu from './components/DownloadMenu.vue'
import AdSlot from './components/AdSlot.vue'
import AdLayout from './layouts/Layout.vue'
import { initAnalytics } from './analytics'
import { applyDetectedDownloadLinks } from './data/downloads'
import './styles/index.scss'

export default defineClientConfig({
  enhance({ app, router }) {
    app.component('BenchReport', BenchReport)
    app.component('DownloadMenu', DownloadMenu)
    app.component('AdSlot', AdSlot)

    // 51.LA pageviews and download/repository click events (production host only).
    initAnalytics()

    // Remember the language the visitor is actually on. The inline script in the site head only
    // auto-redirects the English home page, so a manual switch in the navbar is never overridden.
    if (typeof window !== 'undefined') {
      const refreshDirectDownloads = () => {
        window.setTimeout(() => {
          void applyDetectedDownloadLinks()
        }, 0)
      }
      refreshDirectDownloads()
      window.addEventListener('load', refreshDirectDownloads, { once: true })

      router.afterEach((to) => {
        try {
          const chinese = to.path === '/zh' || to.path.startsWith('/zh/')
          window.localStorage.setItem('rg-locale', chinese ? 'zh' : 'en')
        } catch {
          /* storage unavailable: keep the browser default */
        }
        refreshDirectDownloads()
      })
    }
  },
  layouts: {
    Layout: AdLayout,
  },
})
