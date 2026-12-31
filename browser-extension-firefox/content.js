// Sadeem Downloader Floating Video & Audio Picker Overlay
// Attaches a calm Libadwaita-styled download button over active <video> elements on any website.

(() => {
  if (window.__sadeemDlInjected) return;
  window.__sadeemDlInjected = true;

  const api = typeof browser !== 'undefined' ? browser : chrome;
  const isArabic = (navigator.language || '').toLowerCase().startsWith('ar');

  const T = isArabic
    ? {
        btn: 'تنزيل بسديم',
        videoTab: 'فيديو',
        audioTab: 'صوت فقط',
        loading: 'جارٍ فحص الجودات المتاحة...',
        offline: 'مدير تنزيلات سديم غير متصل — شغّل التطبيق أولاً',
        audioFormat: 'الصيغة',
        audioQuality: 'الدقة',
        downloadAudio: 'تنزيل الصوت الآن',
        bestVideo: 'أفضل جودة متاحة (MP4)',
        directStreams: 'بث مباشر مكتشف',
        sent: 'أُضيف إلى مدير تنزيلات سديم ✓',
        openApp: 'خيارات متقدمة في التطبيق...',
      }
    : {
        btn: 'Sadeem DL',
        videoTab: 'Video',
        audioTab: 'Audio Only',
        loading: 'Probing available qualities...',
        offline: 'Sadeem Downloader offline — launch app first',
        audioFormat: 'Format',
        audioQuality: 'Bitrate',
        downloadAudio: 'Download Audio',
        bestVideo: 'Best Available (MP4)',
        directStreams: 'Detected Streams',
        sent: 'Added to Sadeem Downloader ✓',
        openApp: 'More options in app...',
      };

  let enabled = true;
  let activeVideo = null;
  let pillRoot = null;
  let menuOpen = false;
  let currentTab = 'video';
  let probeCacheUrl = '';
  let probeCacheData = null;
  let effectiveMediaUrl = '';
  let detectedStreams = [];
  let selectedAudioFormat = 'mp3';
  let selectedAudioBitrate = 320;
  let repositionRaf = 0;

  function formatBytes(b) {
    if (!b || b <= 0) return '';
    const u = ['B', 'KB', 'MB', 'GB'];
    let i = 0;
    let n = b;
    while (n >= 1024 && i < u.length - 1) {
      n /= 1024;
      i++;
    }
    return `${n >= 10 ? n.toFixed(0) : n.toFixed(1)} ${u[i]}`;
  }

  function sendMsg(msg) {
    return new Promise((resolve) => {
      try {
        const res = api.runtime.sendMessage(msg, (r) => resolve(r || { ok: false }));
        if (res && typeof res.then === 'function') {
          res.then((r) => resolve(r || { ok: false })).catch(() => resolve({ ok: false }));
        }
      } catch (_e) {
        resolve({ ok: false });
      }
    });
  }

  function ensurePill() {
    if (pillRoot) return pillRoot;
    pillRoot = document.createElement('div');
    pillRoot.id = 'sadeem-dl-floating-root';
    pillRoot.setAttribute('dir', isArabic ? 'rtl' : 'ltr');
    pillRoot.innerHTML = `
      <button type="button" class="sadeem-dl-pill-btn" title="${T.btn}">
        <span class="sadeem-dl-pill-dot">⬇</span>
        <span class="sadeem-dl-pill-label">${T.btn}</span>
      </button>
      <div class="sadeem-dl-popover" hidden>
        <div class="sadeem-dl-pop-tabs">
          <button type="button" class="sadeem-dl-tab active" data-tab="video">${T.videoTab}</button>
          <button type="button" class="sadeem-dl-tab" data-tab="audio">${T.audioTab}</button>
        </div>
        <div class="sadeem-dl-pop-body"></div>
        <div class="sadeem-dl-pop-footer">
          <button type="button" class="sadeem-dl-link-btn" data-action="open-dialog">${T.openApp}</button>
        </div>
      </div>
    `;
    document.documentElement.appendChild(pillRoot);

    const btn = pillRoot.querySelector('.sadeem-dl-pill-btn');
    const popover = pillRoot.querySelector('.sadeem-dl-popover');

    btn.addEventListener('click', async (ev) => {
      ev.preventDefault();
      ev.stopPropagation();
      menuOpen = !menuOpen;
      popover.hidden = !menuOpen;
      if (menuOpen) {
        await loadAndRenderMenu();
      }
    });

    pillRoot.querySelectorAll('.sadeem-dl-tab').forEach((tabBtn) => {
      tabBtn.addEventListener('click', (ev) => {
        ev.preventDefault();
        ev.stopPropagation();
        currentTab = tabBtn.dataset.tab;
        pillRoot.querySelectorAll('.sadeem-dl-tab').forEach((b) =>
          b.classList.toggle('active', b.dataset.tab === currentTab)
        );
        renderMenuBody();
      });
    });

    pillRoot.querySelector('[data-action="open-dialog"]').addEventListener('click', async (ev) => {
      ev.preventDefault();
      ev.stopPropagation();
      await sendMsg({
        type: 'download',
        request: {
          url: window.location.href,
          kind: 'media',
          media_title: document.title || '',
          open_dialog: true,
          start_immediately: false,
        },
      });
      closeMenu();
    });

    document.addEventListener('click', (ev) => {
      if (menuOpen && pillRoot && !pillRoot.contains(ev.target)) {
        closeMenu();
      }
    });

    return pillRoot;
  }

  function closeMenu() {
    menuOpen = false;
    if (pillRoot) {
      const pop = pillRoot.querySelector('.sadeem-dl-popover');
      if (pop) pop.hidden = true;
    }
  }

  function showToast(text) {
    if (!pillRoot) return;
    const body = pillRoot.querySelector('.sadeem-dl-pop-body');
    if (body) {
      body.innerHTML = `<div class="sadeem-dl-toast">${text}</div>`;
      setTimeout(() => closeMenu(), 1200);
    }
  }

  function collectDomMediaUrls() {
    const urls = [];
    const seen = new Set();
    const pushUrl = (u, label) => {
      if (!u || typeof u !== 'string') return;
      if (!u.startsWith('http://') && !u.startsWith('https://')) return;
      if (seen.has(u)) return;
      seen.add(u);
      const low = u.toLowerCase();
      const type = low.includes('.m3u8') ? 'hls' : low.includes('.mpd') ? 'dash' : 'video';
      urls.push({ url: u, type, label, size: null });
    };
    const vids = activeVideo ? [activeVideo, ...document.querySelectorAll('video')] : Array.from(document.querySelectorAll('video'));
    for (const v of vids) {
      pushUrl(v.currentSrc, 'HTML5 Video');
      pushUrl(v.src, 'HTML5 Video');
      for (const s of v.querySelectorAll('source')) {
        pushUrl(s.src, s.getAttribute('label') || s.getAttribute('res') || 'HTML5 Video');
      }
    }
    return urls;
  }

  async function triggerMediaDownload(opts) {
    const targetUrl = opts.url || effectiveMediaUrl || window.location.href;
    const res = await sendMsg({
      type: 'download',
      request: {
        url: targetUrl,
        kind: opts.kind || 'media',
        media_format_id: opts.formatId || null,
        media_audio_only: Boolean(opts.audioOnly),
        media_audio_format: opts.audioFormat || null,
        media_audio_bitrate: opts.audioBitrate || null,
        media_title: opts.title || probeCacheData?.title || document.title || '',
        start_immediately: true,
      },
    });
    if (res && res.ok) {
      showToast(T.sent);
    } else {
      showToast(T.offline);
    }
  }

  async function loadAndRenderMenu() {
    const body = pillRoot.querySelector('.sadeem-dl-pop-body');
    body.innerHTML = `<div class="sadeem-dl-loading">${T.loading}</div>`;

    const streamsResp = await sendMsg({ type: 'get-tab-streams' });
    const netStreams = (streamsResp && Array.isArray(streamsResp.streams)) ? streamsResp.streams : [];
    const domStreams = collectDomMediaUrls();
    const merged = [...netStreams];
    for (const ds of domStreams) {
      if (!merged.some((m) => m.url === ds.url)) merged.push(ds);
    }
    detectedStreams = merged;

    const pageUrl = window.location.href;
    if (probeCacheUrl !== pageUrl || !probeCacheData) {
      effectiveMediaUrl = pageUrl;
      const res = await sendMsg({ type: 'probe-media', url: pageUrl });
      if (res && res.ok && res.data?.media) {
        probeCacheUrl = pageUrl;
        probeCacheData = res.data.media;
        effectiveMediaUrl = pageUrl;
      } else if (res && res.error === 'offline') {
        body.innerHTML = `<div class="sadeem-dl-error">${T.offline}</div>`;
        return;
      } else {
        // Universal fallback for ANY custom website: probe detected HLS (.m3u8) / DASH (.mpd) master stream!
        const adaptive = detectedStreams.find((s) => s.type === 'hls' || s.type === 'dash');
        if (adaptive) {
          const streamProbe = await sendMsg({ type: 'probe-media', url: adaptive.url });
          if (streamProbe && streamProbe.ok && streamProbe.data?.media) {
            probeCacheUrl = pageUrl;
            probeCacheData = streamProbe.data.media;
            effectiveMediaUrl = adaptive.url;
          } else {
            probeCacheUrl = pageUrl;
            probeCacheData = null;
            effectiveMediaUrl = adaptive.url;
          }
        } else {
          const direct = detectedStreams.find((s) => s.type === 'video' || s.type === 'audio');
          probeCacheUrl = pageUrl;
          probeCacheData = null;
          effectiveMediaUrl = direct ? direct.url : pageUrl;
        }
      }
    }
    renderMenuBody();
  }

  function renderMenuBody() {
    if (!pillRoot) return;
    const body = pillRoot.querySelector('.sadeem-dl-pop-body');
    body.innerHTML = '';

    if (currentTab === 'video') {
      const formats = probeCacheData?.video_formats || [];
      if (formats.length > 0) {
        for (const f of formats) {
          const row = document.createElement('button');
          row.type = 'button';
          row.className = 'sadeem-dl-opt-row';
          const sz = formatBytes(f.filesize);
          row.innerHTML = `
            <span class="sadeem-dl-opt-title">${f.label}</span>
            <span class="sadeem-dl-opt-meta">${sz}</span>
          `;
          row.addEventListener('click', (e) => {
            e.preventDefault();
            e.stopPropagation();
            triggerMediaDownload({ formatId: f.format_id, audioOnly: false });
          });
          body.appendChild(row);
        }
      } else {
        const bestBtn = document.createElement('button');
        bestBtn.type = 'button';
        bestBtn.className = 'sadeem-dl-opt-row';
        bestBtn.innerHTML = `<span class="sadeem-dl-opt-title">${T.bestVideo}</span>`;
        bestBtn.addEventListener('click', (e) => {
          e.preventDefault();
          e.stopPropagation();
          const directSrc = activeVideo?.currentSrc && activeVideo.currentSrc.startsWith('http')
            ? activeVideo.currentSrc
            : window.location.href;
          triggerMediaDownload({ url: directSrc, audioOnly: false });
        });
        body.appendChild(bestBtn);
      }

      if (detectedStreams.length > 0) {
        const sec = document.createElement('div');
        sec.className = 'sadeem-dl-section-title';
        sec.textContent = T.directStreams;
        body.appendChild(sec);
        for (const s of detectedStreams.slice(0, 4)) {
          const row = document.createElement('button');
          row.type = 'button';
          row.className = 'sadeem-dl-opt-row';
          row.innerHTML = `
            <span class="sadeem-dl-opt-title">${s.label}</span>
            <span class="sadeem-dl-opt-meta">${formatBytes(s.size)}</span>
          `;
          row.addEventListener('click', (e) => {
            e.preventDefault();
            e.stopPropagation();
            triggerMediaDownload({
              url: s.url,
              kind: s.type === 'hls' || s.type === 'dash' ? 'media' : 'http',
              audioOnly: false,
            });
          });
          body.appendChild(row);
        }
      }
    } else {
      // Audio Only tab with format + bitrate picker
      const wrap = document.createElement('div');
      wrap.className = 'sadeem-dl-audio-panel';

      const fmtLabel = document.createElement('div');
      fmtLabel.className = 'sadeem-dl-section-title';
      fmtLabel.textContent = T.audioFormat;
      wrap.appendChild(fmtLabel);

      const fmtRow = document.createElement('div');
      fmtRow.className = 'sadeem-dl-chip-row';
      for (const fmt of ['mp3', 'm4a', 'opus', 'flac']) {
        const chip = document.createElement('button');
        chip.type = 'button';
        chip.className = `sadeem-dl-chip ${selectedAudioFormat === fmt ? 'active' : ''}`;
        chip.textContent = fmt.toUpperCase();
        chip.addEventListener('click', (e) => {
          e.preventDefault();
          e.stopPropagation();
          selectedAudioFormat = fmt;
          renderMenuBody();
        });
        fmtRow.appendChild(chip);
      }
      wrap.appendChild(fmtRow);

      if (selectedAudioFormat !== 'flac') {
        const brLabel = document.createElement('div');
        brLabel.className = 'sadeem-dl-section-title';
        brLabel.textContent = T.audioQuality;
        wrap.appendChild(brLabel);

        const brRow = document.createElement('div');
        brRow.className = 'sadeem-dl-chip-row';
        const presets = probeCacheData?.audio_bitrate_presets || [320, 256, 192, 128, 96];
        for (const br of presets) {
          const chip = document.createElement('button');
          chip.type = 'button';
          chip.className = `sadeem-dl-chip ${selectedAudioBitrate === br ? 'active' : ''}`;
          chip.textContent = `${br}k`;
          chip.addEventListener('click', (e) => {
            e.preventDefault();
            e.stopPropagation();
            selectedAudioBitrate = br;
            renderMenuBody();
          });
          brRow.appendChild(chip);
        }
        wrap.appendChild(brRow);
      }

      const goBtn = document.createElement('button');
      goBtn.type = 'button';
      goBtn.className = 'sadeem-dl-primary-btn';
      goBtn.textContent =
        selectedAudioFormat === 'flac'
          ? `${T.downloadAudio} (FLAC)`
          : `${T.downloadAudio} (${selectedAudioFormat.toUpperCase()} · ${selectedAudioBitrate} kbps)`;
      goBtn.addEventListener('click', (e) => {
        e.preventDefault();
        e.stopPropagation();
        triggerMediaDownload({
          audioOnly: true,
          audioFormat: selectedAudioFormat,
          audioBitrate: selectedAudioBitrate,
        });
      });
      wrap.appendChild(goBtn);
      body.appendChild(wrap);
    }
  }

  function findBestVisibleVideo() {
    const videos = Array.from(document.querySelectorAll('video'));
    let best = null;
    let bestArea = 0;
    for (const v of videos) {
      const rect = v.getBoundingClientRect();
      if (rect.width < 220 || rect.height < 130) continue;
      if (rect.bottom < 0 || rect.top > window.innerHeight) continue;
      const area = rect.width * rect.height;
      const playingBonus = !v.paused ? 1.5 : 1.0;
      if (area * playingBonus > bestArea) {
        bestArea = area * playingBonus;
        best = v;
      }
    }
    return best;
  }

  function positionPill() {
    repositionRaf = 0;
    if (!enabled) {
      if (pillRoot) pillRoot.style.display = 'none';
      return;
    }
    const vid = findBestVisibleVideo();
    activeVideo = vid;
    if (!vid) {
      if (pillRoot && !menuOpen) pillRoot.style.display = 'none';
      return;
    }
    const root = ensurePill();
    const rect = vid.getBoundingClientRect();
    root.style.display = 'block';
    const top = Math.max(8, Math.round(rect.top + 10));
    const rightGap = Math.max(8, Math.round(window.innerWidth - rect.right + 10));
    root.style.top = `${top}px`;
    root.style.right = `${rightGap}px`;
  }

  function schedulePosition() {
    if (!repositionRaf) {
      repositionRaf = requestAnimationFrame(positionPill);
    }
  }

  sendMsg({ type: 'get-settings' }).then((res) => {
    if (res && res.settings) {
      enabled = res.settings.floatingButtonEnabled !== false;
    }
    schedulePosition();
  });

  api.runtime.onMessage?.addListener((msg) => {
    if (msg?.type === 'sadeem-streams-updated' && Array.isArray(msg.streams)) {
      detectedStreams = msg.streams;
    }
  });

  window.addEventListener('scroll', schedulePosition, { passive: true });
  window.addEventListener('resize', schedulePosition, { passive: true });
  document.addEventListener('play', schedulePosition, true);
  document.addEventListener('loadedmetadata', schedulePosition, true);

  const observer = new MutationObserver(() => schedulePosition());
  observer.observe(document.documentElement, { childList: true, subtree: true });
  setInterval(schedulePosition, 2000);
})();
