import type {
  BuddyRuntimeSettings,
  CatRuntimeSettings,
  Language,
  ModelMode,
  StatsRuntimeSettings,
} from '@/runtime/protocol'

import { acceptanceLog } from '@/runtime/acceptanceLog'

import { translate } from './i18n'

const STATS_PAGE_COUNT = 2

function formatNumber(value: number): string {
  if (value >= 10_000_000) return `${(value / 10_000).toFixed(2)}w`
  if (value >= 100_000) return `${(value / 1_000).toFixed(2)}k`
  return value.toLocaleString()
}

function formatTime(seconds: number): string {
  if (seconds < 60) return `${seconds}s`

  const hours = Math.floor(seconds / 3600)
  const minutes = Math.floor((seconds % 3600) / 60)

  if (hours > 0) return `${hours}h${minutes}m`
  return `${minutes}m`
}

function escapeHtml(value: string): string {
  return value
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#039;')
}

export class PetUi {
  readonly surface: HTMLElement
  readonly canvas: HTMLCanvasElement
  readonly backgroundImage: HTMLImageElement
  readonly keyImages: HTMLElement

  private readonly loadingOverlay: HTMLElement
  private readonly loadingText: HTMLElement
  private readonly statsPanel: HTMLElement
  private readonly statsPillWrap: HTMLElement
  private readonly statsPill: HTMLElement
  private readonly statsDetail: HTMLElement
  private readonly buddyReactionToast: HTMLElement
  private readonly pressedKeyImages = new Map<string, HTMLImageElement>()
  private reactionTimer?: ReturnType<typeof setTimeout>

  private language: Language = 'zh-CN'
  private loading = true
  private showDetails = false
  private statsPage = 0
  private stats: StatsRuntimeSettings
  private buddy: BuddyRuntimeSettings
  private modelMode: ModelMode = 'standard'

  constructor(
    root: HTMLElement,
    stats: StatsRuntimeSettings,
    buddy: BuddyRuntimeSettings,
    language: Language,
  ) {
    this.stats = stats
    this.buddy = buddy
    this.language = language

    root.innerHTML = `
      <div id="pet-surface">
        <img id="background-image" class="pet-layer" alt="" hidden>
        <canvas id="live2dCanvas"></canvas>
        <div id="key-images" class="pet-layer"></div>
        <div id="loading-overlay"><span id="loading-text"></span></div>
        <div id="stats-panel" class="stats-panel">
          <span id="stats-pill-wrap" class="pill-glow"><span id="stats-pill" class="stat-pill"></span></span>
          <div id="stats-detail" class="stats-detail" hidden></div>
        </div>
        <div id="buddy-reaction-toast" class="buddy-reaction-toast" hidden></div>
      </div>
    `

    this.surface = root.querySelector('#pet-surface') as HTMLElement
    this.canvas = root.querySelector('#live2dCanvas') as HTMLCanvasElement
    this.backgroundImage = root.querySelector('#background-image') as HTMLImageElement
    this.keyImages = root.querySelector('#key-images') as HTMLElement
    this.loadingOverlay = root.querySelector('#loading-overlay') as HTMLElement
    this.loadingText = root.querySelector('#loading-text') as HTMLElement
    this.statsPanel = root.querySelector('#stats-panel') as HTMLElement
    this.statsPillWrap = root.querySelector('#stats-pill-wrap') as HTMLElement
    this.statsPill = root.querySelector('#stats-pill') as HTMLElement
    this.statsDetail = root.querySelector('#stats-detail') as HTMLElement
    this.buddyReactionToast = root.querySelector('#buddy-reaction-toast') as HTMLElement

    this.statsPanel.addEventListener('mousedown', event => event.stopPropagation())
    this.statsPanel.addEventListener('contextmenu', (event) => {
      event.preventDefault()
      event.stopPropagation()

      this.showDetails = !this.showDetails
      if (this.showDetails) this.statsPage = 0
      this.renderStatsDetails()
      this.logStatsBounds()
      acceptanceLog('capsule', 'details', {
        open: this.showDetails,
        page: this.statsPage,
      })
    })
    this.statsDetail.addEventListener('mousedown', (event) => {
      if (event.button !== 0 || !this.showDetails) return

      event.preventDefault()
      event.stopPropagation()
      // Stats refreshes can replace the detail children between press and release.
      this.statsPage = (this.statsPage + 1) % STATS_PAGE_COUNT
      this.renderStatsDetails()
      this.logStatsBounds()
      acceptanceLog('capsule', 'page', {
        page: this.statsPage,
      })
    })

    this.setLanguage(language)
    this.updateLoading()
    this.update(stats, buddy, this.modelMode)
  }

  setLanguage(language: Language): void {
    this.language = language
    this.updateLoading()
    this.renderStats()
  }

  setLoading(loading: boolean): void {
    this.loading = loading
    this.updateLoading()
  }

  setBackground(source?: string): void {
    if (!source) {
      this.backgroundImage.hidden = true
      this.backgroundImage.removeAttribute('src')
      return
    }

    this.backgroundImage.src = source
    this.backgroundImage.hidden = false
  }

  setKeyImage(key: string, source: string): void {
    this.removeKeyImage(key)

    const image = document.createElement('img')
    image.className = 'pet-layer'
    image.alt = ''
    image.src = source
    this.keyImages.append(image)
    this.pressedKeyImages.set(key, image)
  }

  removeKeyImage(key: string): void {
    const image = this.pressedKeyImages.get(key)
    if (!image) return

    image.remove()
    this.pressedKeyImages.delete(key)
  }

  clearKeyImages(): void {
    this.keyImages.replaceChildren()
    this.pressedKeyImages.clear()
  }

  applyCatWindow(cat: CatRuntimeSettings): void {
    this.surface.style.opacity = String(cat.window.opacity / 100)
    this.surface.style.borderRadius = `${cat.window.radius}%`
    this.surface.classList.toggle('mirror-x', cat.model.mirror)
  }

  update(
    stats: StatsRuntimeSettings,
    buddy: BuddyRuntimeSettings,
    modelMode: ModelMode,
  ): void {
    this.stats = stats
    this.buddy = buddy
    this.modelMode = modelMode
    this.renderStats()
  }

  showBuddyReaction(nickname: string, emoji: string): void {
    if (this.reactionTimer) clearTimeout(this.reactionTimer)
    this.buddyReactionToast.textContent = `${emoji} ${nickname}`
    this.buddyReactionToast.hidden = false
    this.reactionTimer = setTimeout(() => {
      this.reactionTimer = undefined
      this.buddyReactionToast.hidden = true
    }, 8_000)
  }

  private updateLoading(): void {
    this.loadingOverlay.hidden = !this.loading
    this.loadingText.textContent = translate(
      this.language,
      'pages.main.hints.switching',
      'Switching',
    )
  }

  private renderStats(): void {
    const { display } = this.stats
    this.statsPanel.hidden = !display.visible
    this.statsPanel.className = `stats-panel ${display.position}`

    const hasOnlineBuddies = this.buddy.peers.some(peer => peer.online)
    this.statsPillWrap.classList.toggle('pill-glow', hasOnlineBuddies)

    this.statsPill.textContent = this.modelMode === 'gamepad'
      ? `🎮${formatNumber(this.stats.todayGamepadPresses)} 🕹️${formatTime(this.stats.todayGamepadStickSeconds)}`
      : `⌨️${formatNumber(this.stats.todayKeyPresses)} 🖱️${formatNumber(this.stats.todayMouseClicks)}`

    this.renderStatsDetails()
  }

  private renderStatsDetails(): void {
    this.statsDetail.hidden = !this.showDetails
    if (!this.showDetails) return

    if (this.statsPage === 1) {
      this.renderBuddyDetails()
      return
    }

    this.renderTodayDetails()
  }

  private logStatsBounds(): void {
    if (!this.showDetails) return

    requestAnimationFrame(() => {
      if (!this.showDetails) return

      const surface = this.surface.getBoundingClientRect()
      const detail = this.statsDetail.getBoundingClientRect()
      const withinSurface = detail.left >= surface.left
        && detail.top >= surface.top
        && detail.right <= surface.right
        && detail.bottom <= surface.bottom

      acceptanceLog('capsule', 'bounds', {
        viewport: { width: innerWidth, height: innerHeight },
        surface: {
          left: surface.left,
          top: surface.top,
          right: surface.right,
          bottom: surface.bottom,
          width: surface.width,
          height: surface.height,
        },
        detail: {
          left: detail.left,
          top: detail.top,
          right: detail.right,
          bottom: detail.bottom,
          width: detail.width,
          height: detail.height,
        },
        withinSurface,
      })
    })
  }

  private renderTodayDetails(): void {
    if (this.modelMode === 'gamepad') {
      this.statsDetail.innerHTML = `
        <div class="detail-section">
          <div class="detail-title">🎮 ${escapeHtml(translate(this.language, 'pages.main.stats.gamepadToday', 'Gamepad today'))}</div>
          <div class="detail-row">
            <span>${escapeHtml(translate(this.language, 'pages.main.stats.gamepadPresses', 'Presses'))}</span>
            <span class="detail-num">${formatNumber(this.stats.todayGamepadPresses)}</span>
          </div>
          <div class="detail-row">
            <span>${escapeHtml(translate(this.language, 'pages.main.stats.gamepadStickTime', 'Stick time'))}</span>
            <span class="detail-num">${formatTime(this.stats.todayGamepadStickSeconds)}</span>
          </div>
        </div>
        <div class="detail-section">
          <div class="detail-title">🕰️ ${escapeHtml(translate(this.language, 'pages.main.stats.lastTime', 'Last time'))}</div>
          <div class="detail-row">
            <span>${escapeHtml(translate(this.language, 'pages.main.stats.gamepadPresses', 'Presses'))}</span>
            <span class="detail-num">${formatNumber(this.stats.lastGamepadPresses)}</span>
          </div>
        </div>
      `
      return
    }

    this.statsDetail.innerHTML = `
      <div class="detail-section">
        <div class="detail-title">📅 ${escapeHtml(translate(this.language, 'pages.main.stats.activeToday', 'Active today'))}</div>
        <div class="detail-row">
          <span class="detail-num">${formatTime(this.stats.todayActiveSeconds)}</span>
        </div>
      </div>
      <div class="detail-section">
        <div class="detail-title">🕰️ ${escapeHtml(translate(this.language, 'pages.main.stats.lastTime', 'Last time'))}</div>
        <div class="detail-row">
          <span>${escapeHtml(translate(this.language, 'pages.main.stats.keys', 'Keys'))}</span>
          <span class="detail-num">${formatNumber(this.stats.lastKeyPresses)}</span>
        </div>
        <div class="detail-row">
          <span>${escapeHtml(translate(this.language, 'pages.main.stats.clicks', 'Clicks'))}</span>
          <span class="detail-num">${formatNumber(this.stats.lastMouseClicks)}</span>
        </div>
      </div>
    `
  }

  private renderBuddyDetails(): void {
    const topPeers = this.buddy.peers
      .filter(peer => peer.online)
      .sort((left, right) =>
        (right.today.key_presses + right.today.mouse_clicks)
        - (left.today.key_presses + left.today.mouse_clicks))
      .slice(0, 3)

    if (topPeers.length === 0) {
      this.statsDetail.innerHTML = `
        <div class="detail-row">
          <span>${escapeHtml(translate(this.language, 'pages.main.stats.noBuddies', 'No buddies online'))}</span>
        </div>
      `
      return
    }

    this.statsDetail.innerHTML = topPeers.map((peer, index) => `
      <div class="detail-peer-row">
        <div class="peer-line">
          <span class="peer-name">${['🥇', '🥈', '🥉'][index]} ${escapeHtml(peer.nickname)}</span>
          <span class="peer-time">⏱️${formatTime(peer.today.active_sec)}</span>
        </div>
        <div class="peer-line peer-stats">
          <span class="detail-num">⌨️${formatNumber(peer.today.key_presses)}</span>
          <span class="detail-num">🖱️${formatNumber(peer.today.mouse_clicks)}</span>
        </div>
      </div>
    `).join('')
  }
}
