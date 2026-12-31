// Sadeem Downloader Cross-Browser Background Script (Chrome / Edge / Brave / Firefox)
// Dual-transport architecture:
//   1) Primary: Universal localhost HTTP API (http://127.0.0.1:17492) -> works seamlessly inside
//      Flatpak, Snap, AppImage, RPM, DEB, and Wine/Bottles browsers without sandbox friction!
//   2) Fallback: Native Messaging host (org.sadeem.downloader) to wake daemon on native browsers.

const api = typeof browser !== 'undefined' ? browser : chrome;
const NATIVE_HOST = 'org.sadeem.downloader';
const DEFAULT_PORT = 17492;

const DEFAULT_EXT_SETTINGS = {
  port: DEFAULT_PORT,
  interceptEnabled: true,
  floatingButtonEnabled: true,
  minSizeKb: 1024,
  excludedHosts: [],
};

// Map<tabId, Array<{url, type, label, size, mime, referer, ts}>>
const tabMediaStreams = new Map();
let cachedSettings = { ...DEFAULT_EXT_SETTINGS };
let cachedHealth = null;

async function loadSettings() {
  try {
    const res = await api.storage.local.get('sadeemDlSettings');
    if (res && res.sadeemDlSettings) {
      cachedSettings = { ...DEFAULT_EXT_SETTINGS, ...res.sadeemDlSettings };
    }
  } catch (_e) {}
  return cachedSettings;
}

async function saveSettings(partial) {
  cachedSettings = { ...cachedSettings, ...partial };
  try {
    await api.storage.local.set({ sadeemDlSettings: cachedSettings });
  } catch (_e) {}
  return cachedSettings;
}

function baseUrl() {
  const port = Number(cachedSettings.port) || DEFAULT_PORT;
  return `http://127.0.0.1:${port}`;
}

async function callNativeFallback(action, payload = {}) {
  return new Promise((resolve) => {
    try {
      if (!api.runtime?.sendNativeMessage) {
        resolve({ ok: false, error: 'nativeMessaging unavailable' });
        return;
      }
      const msg = { action, port: Number(cachedSettings.port) || DEFAULT_PORT, payload };
      const maybePromise = api.runtime.sendNativeMessage(NATIVE_HOST, msg, (resp) => {
        if (api.runtime.lastError) {
          resolve({ ok: false, error: api.runtime.lastError.message });
        } else {
          resolve(resp || { ok: false, error: 'empty native response' });
        }
      });
      if (maybePromise && typeof maybePromise.then === 'function') {
        maybePromise.then((r) => resolve(r || { ok: false })).catch((e) => resolve({ ok: false, error: String(e) }));
      }
    } catch (err) {
      resolve({ ok: false, error: String(err) });
    }
  });
}

async function callLocalApi(path, method = 'GET', body = null, nativeAction = null) {
  const url = `${baseUrl()}${path}`;
  const init = {
    method,
    headers: {
      'X-Sadeem-DL': '1',
      ...(body ? { 'Content-Type': 'application/json' } : {}),
    },
    ...(body ? { body: JSON.stringify(body) } : {}),
  };

  try {
    const resp = await fetch(url, init);
    const data = await resp.json().catch(() => ({}));
    if (resp.ok) {
      return { ok: true, data, transport: 'localhost' };
    }
    return { ok: false, error: data.error || `HTTP ${resp.status}`, data };
  } catch (_netErr) {
    // Daemon may not be started yet on a native browser -> try waking via Native Messaging
    if (nativeAction) {
      const nativeRes = await callNativeFallback(nativeAction, body || {});
      if (nativeRes && nativeRes.ok) {
        return { ok: true, data: nativeRes.data || nativeRes, transport: 'native' };
      }
    }
    return { ok: false, error: 'offline' };
  }
}

async function getCookieHeaderForUrl(targetUrl) {
  try {
    if (!api.cookies?.getAll || !targetUrl || !targetUrl.startsWith('http')) return '';
    const cookies = await api.cookies.getAll({ url: targetUrl });
    if (!Array.isArray(cookies) || cookies.length === 0) return '';
    return cookies.map((c) => `${c.name}=${c.value}`).join('; ');
  } catch (_e) {
    return '';
  }
}

async function sendDownloadToApp(req) {
  const cookie = req.headers?.cookie || (await getCookieHeaderForUrl(req.url));
  const payload = {
    url: req.url,
    kind: req.kind || null,
    filename: req.filename || null,
    media_format_id: req.media_format_id || null,
    media_audio_only: Boolean(req.media_audio_only),
    media_audio_format: req.media_audio_format || null,
    media_audio_bitrate: req.media_audio_bitrate || null,
    media_title: req.media_title || null,
    open_dialog: Boolean(req.open_dialog),
    start_immediately: req.start_immediately !== false,
    headers: {
      user_agent: navigator.userAgent || '',
      referer: req.referer || req.headers?.referer || '',
      cookie,
    },
  };
  return callLocalApi('/api/v1/add', 'POST', payload, 'add');
}

// --- Media Stream Sniffer (HLS / DASH / direct video & audio) ---

function classifyMediaStream(url, contentType, contentLength) {
  const lowerUrl = (url || '').toLowerCase();
  const cleanPath = lowerUrl.split('?')[0].split('#')[0];
  const lowerCt = (contentType || '').toLowerCase();

  // Always capture HLS & DASH adaptive playlists (contain all resolutions on custom streaming sites!)
  if (cleanPath.endsWith('.m3u8') || lowerUrl.includes('.m3u8?') || lowerCt.includes('mpegurl')) {
    return { type: 'hls', label: 'HLS Stream (.m3u8)' };
  }
  if (cleanPath.endsWith('.mpd') || lowerUrl.includes('.mpd?') || lowerCt.includes('dash+xml')) {
    return { type: 'dash', label: 'DASH Stream (.mpd)' };
  }
  // Ignore tiny HLS/DASH fragment chunks (.ts / .m4s / range=)
  if (cleanPath.endsWith('.ts') || cleanPath.endsWith('.m4s')) {
    return null;
  }
  const hasMinVideoSize = !contentLength || contentLength >= 200 * 1024;
  if (
    hasMinVideoSize &&
    (lowerCt.startsWith('video/') ||
      /\.(mp4|webm|mkv|mov|m4v|flv)$/.test(cleanPath))
  ) {
    const ext =
      lowerCt.startsWith('video/')
        ? lowerCt.split('/')[1]?.split(';')[0]?.toUpperCase() || 'VIDEO'
        : cleanPath.split('.').pop().toUpperCase();
    return { type: 'video', label: `Direct ${ext}` };
  }
  const hasMinAudioSize = !contentLength || contentLength >= 100 * 1024;
  if (
    hasMinAudioSize &&
    (lowerCt.startsWith('audio/') ||
      /\.(mp3|m4a|opus|ogg|flac|aac)$/.test(cleanPath))
  ) {
    const ext =
      lowerCt.startsWith('audio/')
        ? lowerCt.split('/')[1]?.split(';')[0]?.toUpperCase() || 'AUDIO'
        : cleanPath.split('.').pop().toUpperCase();
    return { type: 'audio', label: `Direct ${ext}` };
  }
  return null;
}

function recordMediaForTab(tabId, stream) {
  if (typeof tabId !== 'number' || tabId < 0) return;
  let list = tabMediaStreams.get(tabId) || [];
  if (list.some((item) => item.url === stream.url)) return;
  list.unshift(stream);
  if (list.length > 20) list = list.slice(0, 20);
  tabMediaStreams.set(tabId, list);
  try {
    api.tabs.sendMessage(tabId, { type: 'sadeem-streams-updated', streams: list }).catch?.(() => {});
  } catch (_e) {}
}

if (api.webRequest?.onHeadersReceived) {
  api.webRequest.onHeadersReceived.addListener(
    (details) => {
      if (details.tabId < 0 || !details.url || details.url.startsWith('http://127.0.0.1:')) return;
      let contentType = '';
      let contentLength = 0;
      for (const h of details.responseHeaders || []) {
        const name = (h.name || '').toLowerCase();
        if (name === 'content-type') contentType = h.value || '';
        if (name === 'content-length') contentLength = parseInt(h.value || '0', 10) || 0;
      }
      const kind = classifyMediaStream(details.url, contentType, contentLength);
      if (kind) {
        recordMediaForTab(details.tabId, {
          url: details.url,
          type: kind.type,
          label: kind.label,
          size: contentLength || null,
          mime: contentType,
          referer: details.initiator || details.documentUrl || '',
          ts: Date.now(),
        });
      }
    },
    { urls: ['http://*/*', 'https://*/*'] },
    ['responseHeaders']
  );
}

api.tabs?.onRemoved?.addListener((tabId) => {
  tabMediaStreams.delete(tabId);
});

api.tabs?.onUpdated?.addListener((tabId, changeInfo) => {
  if (changeInfo.url) {
    tabMediaStreams.delete(tabId);
  }
});

// --- Automatic Download Interception ---

function shouldInterceptDownload(downloadItem) {
  if (!cachedSettings.interceptEnabled) return false;
  const url = downloadItem.finalUrl || downloadItem.url || '';
  if (!url.startsWith('http://') && !url.startsWith('https://') && !url.startsWith('magnet:')) {
    return false;
  }
  if (url.startsWith('http://127.0.0.1:')) return false;

  try {
    const host = new URL(url).hostname.toLowerCase();
    if ((cachedSettings.excludedHosts || []).some((h) => host === h || host.endsWith('.' + h))) {
      return false;
    }
  } catch (_e) {}

  const exts = cachedHealth?.intercept_extensions || [
    'zip', 'rar', '7z', 'tar', 'gz', 'xz', 'zst', 'iso', 'img',
    'rpm', 'deb', 'appimage', 'flatpak', 'flatpakref', 'exe', 'msi', 'dmg',
    'mp4', 'mkv', 'webm', 'mp3', 'flac', 'pdf', 'torrent',
  ];
  const minBytes = (cachedHealth?.min_intercept_size_kb ?? cachedSettings.minSizeKb ?? 1024) * 1024;
  const filename = (downloadItem.filename || url.split('?')[0] || '').toLowerCase();
  const extMatch = exts.some((ext) => filename.endsWith('.' + ext.toLowerCase()));
  const sizeMatch = typeof downloadItem.fileSize === 'number' && downloadItem.fileSize >= minBytes;

  return extMatch || sizeMatch;
}

if (api.downloads?.onCreated) {
  api.downloads.onCreated.addListener(async (item) => {
    await loadSettings();
    const health = await callLocalApi('/api/v1/health', 'GET', null, 'health');
    if (!health.ok) return;
    cachedHealth = health.data;

    if (!shouldInterceptDownload(item)) return;

    const url = item.finalUrl || item.url;
    const filename = item.filename ? item.filename.split(/[\\/]/).pop() : null;
    const res = await sendDownloadToApp({
      url,
      filename,
      referer: item.referrer || '',
      start_immediately: true,
    });
    if (res.ok) {
      try {
        await api.downloads.cancel(item.id);
        await api.downloads.erase({ id: item.id });
      } catch (_e) {}
    }
  });
}

// --- Context Menus ---

function setupContextMenus() {
  try {
    api.contextMenus.removeAll(() => {
      api.contextMenus.create({
        id: 'sadeem-dl-link',
        title: 'Download with Sadeem Downloader',
        contexts: ['link', 'video', 'audio', 'image'],
      });
      api.contextMenus.create({
        id: 'sadeem-dl-page-media',
        title: 'Download Video/Audio from this page',
        contexts: ['page'],
      });
    });
  } catch (_e) {}
}

api.runtime.onInstalled.addListener(() => {
  loadSettings();
  setupContextMenus();
});

api.runtime.onStartup?.addListener(() => {
  loadSettings();
  setupContextMenus();
});

api.contextMenus?.onClicked?.addListener(async (info, tab) => {
  await loadSettings();
  if (info.menuItemId === 'sadeem-dl-link') {
    const targetUrl = info.linkUrl || info.srcUrl;
    if (targetUrl) {
      await sendDownloadToApp({
        url: targetUrl,
        referer: tab?.url || '',
        open_dialog: false,
        start_immediately: true,
      });
    }
  } else if (info.menuItemId === 'sadeem-dl-page-media' && tab?.url) {
    await sendDownloadToApp({
      url: tab.url,
      kind: 'media',
      referer: tab.url,
      open_dialog: true,
      start_immediately: false,
    });
  }
});

// --- Message Router for Content Script & Popup ---

api.runtime.onMessage.addListener((msg, sender, sendResponse) => {
  (async () => {
    await loadSettings();
    switch (msg?.type) {
      case 'get-settings': {
        sendResponse({ ok: true, settings: cachedSettings });
        break;
      }
      case 'save-settings': {
        const updated = await saveSettings(msg.settings || {});
        sendResponse({ ok: true, settings: updated });
        break;
      }
      case 'health': {
        const res = await callLocalApi('/api/v1/health', 'GET', null, 'health');
        if (res.ok) cachedHealth = res.data;
        sendResponse(res);
        break;
      }
      case 'downloads': {
        const res = await callLocalApi('/api/v1/downloads', 'GET', null, 'downloads');
        sendResponse(res);
        break;
      }
      case 'focus': {
        const res = await callLocalApi('/api/v1/focus', 'POST', {}, 'focus');
        sendResponse(res);
        break;
      }
      case 'get-tab-streams': {
        const tid = msg.tabId ?? sender?.tab?.id;
        sendResponse({ ok: true, streams: tabMediaStreams.get(tid) || [] });
        break;
      }
      case 'probe-media': {
        const targetUrl = msg.url || sender?.tab?.url;
        const cookie = await getCookieHeaderForUrl(targetUrl);
        const res = await callLocalApi(
          '/api/v1/probe',
          'POST',
          {
            url: targetUrl,
            headers: {
              user_agent: navigator.userAgent || '',
              referer: sender?.tab?.url || targetUrl || '',
              cookie,
            },
          },
          'probe'
        );
        sendResponse(res);
        break;
      }
      case 'download': {
        const res = await sendDownloadToApp({
          ...msg.request,
          referer: msg.request?.referer || sender?.tab?.url || '',
        });
        sendResponse(res);
        break;
      }
      default:
        sendResponse({ ok: false, error: 'unknown message' });
    }
  })();
  return true;
});

loadSettings().then(() => {
  // Announce presence to Sadeem Downloader so the Extensions dialog immediately shows "Connected ✓"
  callLocalApi('/api/v1/health', 'GET', null, null).then((res) => {
    if (res.ok) cachedHealth = res.data;
  });
});
setupContextMenus();
