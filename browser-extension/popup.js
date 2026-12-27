const api = typeof browser !== 'undefined' ? browser : chrome;
const isAr = (navigator.language || '').toLowerCase().startsWith('ar');

if (isAr) {
  document.documentElement.dir = 'rtl';
  document.getElementById('app-title').textContent = 'مدير تنزيلات سديم';
  document.getElementById('open-app-btn').textContent = 'فتح';
  document.getElementById('lbl-intercept').textContent = 'اعتراض تنزيلات الملفات تلقائياً';
  document.getElementById('lbl-floating').textContent = 'الزر العائم فوق الفيديوهات';
  document.getElementById('lbl-current-page').textContent = 'وسائط الصفحة الحالية';
  document.getElementById('dl-page-video').textContent = 'تنزيل فيديو / صوت من هذه الصفحة...';
  document.getElementById('transport-note').textContent =
    'متوافق مع متصفحات Flatpak وRPM وDEB وAppImage عبر 127.0.0.1:17492';
}

function sendMsg(msg) {
  return new Promise((resolve) => {
    const res = api.runtime.sendMessage(msg, (r) => resolve(r || { ok: false }));
    if (res && typeof res.then === 'function') {
      res.then((r) => resolve(r || { ok: false })).catch(() => resolve({ ok: false }));
    }
  });
}

async function init() {
  const sRes = await sendMsg({ type: 'get-settings' });
  const chkI = document.getElementById('chk-intercept');
  const chkF = document.getElementById('chk-floating');
  if (sRes?.settings) {
    chkI.checked = sRes.settings.interceptEnabled !== false;
    chkF.checked = sRes.settings.floatingButtonEnabled !== false;
  }

  chkI.addEventListener('change', () =>
    sendMsg({ type: 'save-settings', settings: { interceptEnabled: chkI.checked } })
  );
  chkF.addEventListener('change', () =>
    sendMsg({ type: 'save-settings', settings: { floatingButtonEnabled: chkF.checked } })
  );

  const statusEl = document.getElementById('conn-status');
  const hRes = await sendMsg({ type: 'health' });
  if (hRes?.ok) {
    statusEl.className = 'status online';
    const act = hRes.data?.active_count || 0;
    statusEl.textContent = isAr
      ? `متصل (${act} نشط)`
      : `Connected (${act} active)`;
  } else {
    statusEl.className = 'status offline';
    statusEl.textContent = isAr ? 'غير متصل بالتطبيق' : 'App not running';
  }

  document.getElementById('open-app-btn').addEventListener('click', () => {
    sendMsg({ type: 'focus' });
  });

  const tabs = await api.tabs.query({ active: true, currentWindow: true });
  const tab = tabs?.[0];
  document.getElementById('dl-page-video').addEventListener('click', async () => {
    if (!tab?.url) return;
    await sendMsg({
      type: 'download',
      request: {
        url: tab.url,
        kind: 'media',
        media_title: tab.title || '',
        open_dialog: true,
        start_immediately: false,
      },
    });
    window.close();
  });

  if (tab?.id != null) {
    const stRes = await sendMsg({ type: 'get-tab-streams', tabId: tab.id });
    const list = document.getElementById('streams-list');
    for (const s of (stRes?.streams || []).slice(0, 5)) {
      const btn = document.createElement('button');
      btn.className = 'stream-item';
      btn.textContent = s.label;
      btn.addEventListener('click', async () => {
        await sendMsg({
          type: 'download',
          request: {
            url: s.url,
            kind: s.type === 'hls' || s.type === 'dash' ? 'media' : 'http',
            start_immediately: true,
          },
        });
        window.close();
      });
      list.appendChild(btn);
    }
  }
}

init();
