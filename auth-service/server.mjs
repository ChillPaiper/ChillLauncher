import { isIP } from 'node:net';
import { createServer } from 'node:http';
import { randomBytes, timingSafeEqual } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const SCOPE = 'account_info offline_access minecraft_server_session';
const SERVICE_REVISION = '2026-09-24-brand-refresh';
const SESSION_LIFETIME_MS = 5 * 60 * 1000;
const MAX_RESPONSE_BYTES = 1024 * 1024;
const MAX_ACTIVE_SESSIONS = 1000;
const BRAND_MARK = `data:image/png;base64,${readFileSync(new URL('./brand-mark.png', import.meta.url)).toString('base64')}`;
const TEKTUR_FONT = readFileSync(new URL('./tektur.woff2', import.meta.url));
const ELY_ICON = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="14" height="14" aria-hidden="true"><rect x="1" y="1" width="22" height="22" rx="4" fill="#00896c"/><path d="M7 5h10v3h-6v2.5h5v3h-5V16h6v3H7z" fill="#fff"/></svg>`;

// Only the local reverse proxy may supply a single, overwritten client IP.
// IPv4-mapped addresses share the IPv4 bucket. Group native IPv6 by /64.
function canonicalAddress(value) {
  if (typeof value !== 'string' || value.includes('%')) return null;
  if (isIP(value) === 4) return value;
  if (isIP(value) !== 6) return null;
  const ip = new URL('http://[' + value + ']/').hostname.slice(1, -1);
  const mapped = /^::ffff:([a-f0-9]+):([a-f0-9]+)$/.exec(ip);
  if (!mapped) return ip;
  const hi = parseInt(mapped[1], 16), lo = parseInt(mapped[2], 16);
  return [hi >> 8, hi & 255, lo >> 8, lo & 255].join('.');
}

export function sourceForRequest(req) {
  const remote = canonicalAddress(req.socket.remoteAddress);
  const forwarded = remote === '127.0.0.1' || remote === '::1'
    ? canonicalAddress(req.headers['x-forwarded-for']) : null;
  const ip = forwarded || remote || 'unknown';
  if (!ip.includes(':')) return ip;
  const [a, b] = ip.split('::');
  const left = a ? a.split(':') : [];
  const right = b ? b.split(':') : [];
  return [...left, ...Array(8 - left.length - right.length).fill('0'), ...right]
    .slice(0, 4).join(':') + '::/64';
}

function randomToken() {
  return randomBytes(32).toString('base64url');
}

function sendJson(res, status, data) {
  const body = JSON.stringify(data);
  res.writeHead(status, {
    'content-type': 'application/json; charset=utf-8',
    'content-length': Buffer.byteLength(body),
    'cache-control': 'no-store',
    'referrer-policy': 'no-referrer',
    'x-content-type-options': 'nosniff',
  });
  res.end(body);
}

function escapeHtml(value) {
  return String(value).replace(/[&<>"']/g, char => ({
    '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;',
  })[char]);
}

function sendPage(res, ok, failureMessage) {
  const isHome = ok === null;
  const title = isHome ? 'Вход в ChillLauncher' : ok ? 'Вход подтверждён' : 'Вход не завершён';
  const message = isHome
    ? 'Откройте ChillLauncher и выберите вход через Ely.by в браузере.'
    : ok
      ? 'Готово. Вернитесь в лаунчер — аккаунт появится автоматически.'
      : failureMessage || 'Вернитесь в лаунчер и попробуйте войти ещё раз.';
  const foot = isHome ? 'Ely.by OAuth' : ok ? 'Вкладку можно закрыть' : 'Повторите вход в приложении';
  const iconSvg = isHome
    ? `<svg viewBox="0 0 20 20" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M7 13L13 7"/><path d="M8.5 7H13v4.5"/></svg>`
    : ok
      ? `<svg viewBox="0 0 20 20" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4.5 10.5l3.5 3.5 7.5-8"/></svg>`
      : `<svg viewBox="0 0 20 20" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M10 6v5"/><circle cx="10" cy="14" r=".75" fill="currentColor" stroke="none"/></svg>`;
  const body = `<!doctype html>
<html lang="ru">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta name="theme-color" content="#08090a">
  <meta name="referrer" content="no-referrer">
  <link rel="icon" href="${BRAND_MARK}">
  <title>${title} · ChillLauncher</title>
  <style>
    @font-face{font-family:"Tektur";src:url("/assets/tektur.woff2") format("woff2");font-weight:400 900;font-stretch:75% 100%;font-display:swap}
    :root{color-scheme:dark;--frame:#08090a;--bg:#0f1011;--panel:#161719;--line:#222326;--text:#f7f8f8;--muted:#8a8f98;--accent:#4593ff;--accent-light:#8fc1ff;--ok:#4cb782;--danger:#eb5757;--font:"Tektur","Segoe UI Variable Text","Segoe UI",system-ui,sans-serif}
    *{box-sizing:border-box;margin:0;padding:0}
    html,body{height:100%}
    body{display:grid;place-items:center;padding:20px;background:var(--frame);color:var(--text);font-family:var(--font);font-size:14px;line-height:1.45;-webkit-font-smoothing:antialiased;text-rendering:optimizeLegibility}
    .card{width:min(100%,440px);background:var(--bg);border:1px solid var(--line);border-radius:16px;box-shadow:0 1px 3px rgba(0,0,0,.4);overflow:hidden}
    .head{display:flex;align-items:center;justify-content:space-between;gap:12px;height:48px;padding:0 18px;border-bottom:1px solid var(--line)}
    .brand{display:flex;align-items:center;gap:9px;font-size:13px;font-weight:600;color:var(--muted)}
    .brand img{width:18px;height:18px;border-radius:4px;object-fit:contain;display:block}
    .provider{display:inline-flex;align-items:center;gap:7px;font-size:12px;font-weight:600;color:#7fd1a1}
    .body{padding:28px 24px 26px}
    .badge{display:grid;place-items:center;width:36px;height:36px;margin-bottom:16px;border-radius:10px;background:rgba(76,183,130,.14);border:1px solid rgba(76,183,130,.32);color:var(--ok)}
    .error .badge{background:rgba(235,87,87,.14);border-color:rgba(235,87,87,.35);color:var(--danger)}
    .home .badge{background:rgba(69,147,255,.16);border-color:rgba(69,147,255,.35);color:var(--accent-light)}
    h1{font-size:22px;font-weight:600;line-height:1.2;letter-spacing:-.015em;color:var(--text);margin-bottom:8px}
    .msg{font-size:14px;line-height:1.5;color:var(--muted)}
    .foot{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:12px 18px;border-top:1px solid var(--line);background:var(--panel);font-size:12px;color:var(--muted)}
    .host{font-family:"Cascadia Mono","JetBrains Mono",Consolas,monospace;font-size:11px}
    @media(max-width:420px){.foot{flex-direction:column;align-items:flex-start;gap:4px}.body{padding:24px 18px 22px}}
  </style>
</head>
<body class="${isHome ? 'home' : ok ? 'success' : 'error'}">
  <main class="card" aria-labelledby="page-title">
    <header class="head">
      <div class="brand"><img src="${BRAND_MARK}" alt=""><span>ChillLauncher</span></div>
      <div class="provider">${ELY_ICON}<span>Ely.by</span></div>
    </header>
    <div class="body">
      <div class="badge" aria-hidden="true">${iconSvg}</div>
      <h1 id="page-title">${title}</h1>
      <p class="msg">${escapeHtml(message)}</p>
    </div>
    <footer class="foot">
      <span>${foot}</span>
      <span class="host">auth.chillpaiper.ru</span>
    </footer>
  </main>
</body>
</html>`;
  res.writeHead(ok === false ? 400 : 200, {
    'content-type': 'text/html; charset=utf-8',
    'content-length': Buffer.byteLength(body),
    'content-security-policy': "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
    'cache-control': 'no-store',
    'referrer-policy': 'no-referrer',
    'x-content-type-options': 'nosniff',
  });
  res.end(body);
}

async function readBody(req, limit = 32 * 1024) {
  let total = 0;
  const chunks = [];
  for await (const chunk of req) {
    total += chunk.length;
    if (total > limit) throw new Error('Request too large');
    chunks.push(chunk);
  }
  return Buffer.concat(chunks).toString('utf8');
}

class ProviderResponseError extends Error {
  constructor(stage, status, code) {
    super(`Ely.by ${stage} returned HTTP ${status}`);
    this.stage = stage;
    this.status = status;
    this.code = code;
  }
}

class TokenValidationError extends Error {
  constructor(fields, token) {
    super('Ely.by returned an invalid token shape');
    this.fields = fields;
    this.types = Object.fromEntries(fields.map((field) => [field, typeof token?.[field]]));
  }
}

async function readProviderJson(response, stage) {
  if (Number(response.headers.get('content-length')) > MAX_RESPONSE_BYTES) {
    throw new Error('Ely.by response too large');
  }
  const reader = response.body?.getReader();
  if (!reader) throw new Error('Empty Ely.by response');
  const chunks = [];
  let total = 0;
  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      total += value.byteLength;
      if (total > MAX_RESPONSE_BYTES) throw new Error('Ely.by response too large');
      chunks.push(value);
    }
  } finally {
    reader.releaseLock();
  }
  const data = JSON.parse(Buffer.concat(chunks).toString('utf8'));
  if (!response.ok) {
    const code = typeof data?.error === 'string' && /^[a-z_]{1,40}$/.test(data.error)
      ? data.error : null;
    throw new ProviderResponseError(stage, response.status, code);
  }
  return data;
}

function loginFailure(error, stage) {
  if (error instanceof TokenValidationError) {
    return `Ely.by вернул токен в неожиданном формате (поля: ${error.fields.join(', ')}).`;
  }
  if (error instanceof ProviderResponseError) {
    if (stage === 'token' && error.code === 'invalid_client') {
      return 'Ошибка настройки Ely.by: проверьте Client ID, Client Secret и адрес возврата.';
    }
    if (stage === 'token' && error.code === 'invalid_request') {
      return 'Ely.by отклонил код входа. Начните вход заново; если ошибка повторится, проверьте адрес возврата.';
    }
    if (stage === 'profile' && error.status === 403) {
      return 'Ely.by не разрешил получить профиль. Проверьте права приложения account_info.';
    }
    return `Ely.by вернул ошибку HTTP ${error.status} при ${stage === 'token' ? 'обмене кода' : 'получении профиля'}.`;
  }
  return stage === 'token'
    ? 'Не удалось связаться с Ely.by или прочитать ответ при обмене кода.'
    : 'Не удалось получить профиль Ely.by после входа.';
}

function normalizeToken(data) {
  const fields = [];
  if (typeof data?.token_type !== 'string' || data.token_type.toLowerCase() !== 'bearer') {
    fields.push('token_type');
  }
  if (typeof data?.access_token !== 'string' || !data.access_token || data.access_token.length > 16 * 1024) {
    fields.push('access_token');
  }
  if (data?.refresh_token != null
    && (typeof data.refresh_token !== 'string' || data.refresh_token.length > 16 * 1024)) {
    fields.push('refresh_token');
  }
  const expires = typeof data?.expires_in === 'string' && /^[0-9]{1,16}$/.test(data.expires_in)
    ? Number(data.expires_in) : data?.expires_in;
  if (typeof expires !== 'number' || !Number.isFinite(expires) || expires < 0) {
    fields.push('expires_in');
  }
  if (fields.length) throw new TokenValidationError(fields, data);
  // Ely.by can report a longer lifetime than the launcher needs to trust.
  // Refresh within a day; a zero lifetime gets a short grace period after
  // the profile endpoint confirms that the new token is currently valid.
  return { ...data, expires_in: Math.max(60, Math.min(Math.floor(expires), 86_400)) };
}

function accountFrom(profile, token, now) {
  if (typeof profile?.uuid !== 'string'
    || !/^(?:[0-9a-f]{32}|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$/i.test(profile.uuid)
    || typeof profile.username !== 'string'
    || !/^[A-Za-z0-9_]{2,16}$/.test(profile.username)) {
    throw new Error('Ely.by returned an invalid profile');
  }
  return {
    type: 'elyby',
    uuid: profile.uuid,
    username: profile.username,
    skin_url: `https://skinsystem.ely.by/skins/${encodeURIComponent(profile.username)}.png`,
    skin_source: 'elyby',
    access_token: token.access_token,
    refresh_token: token.refresh_token ?? null,
    expires_at: Math.floor(now() / 1000) + token.expires_in,
    authlib_injector_host: 'https://account.ely.by/api/authlib-injector/',
  };
}

export function createAuthServer({ clientId, clientSecret, publicBaseUrl, fetchImpl = fetch, now = Date.now }) {
  if (!clientId || !clientSecret) throw new Error('ELYBY_CLIENT_ID and ELYBY_CLIENT_SECRET are required');
  const base = new URL(publicBaseUrl);
  if (base.protocol !== 'https:' || base.username || base.password || base.search || base.hash || base.pathname !== '/') {
    throw new Error('PUBLIC_BASE_URL must be an HTTPS origin');
  }
  const callback = new URL('/v1/elyby/callback', base);
  const sessions = new Map();
  const rate = new Map();
  const byState = new Map();
  const activeBySource = new Map();
  function forgetSession(id) {
    const session = sessions.get(id);
    if (!session) return;
    sessions.delete(id);
    byState.delete(session.state);
    const count = activeBySource.get(session.source) - 1;
    if (count) activeBySource.set(session.source, count);
    else activeBySource.delete(session.source);
  }

  async function providerRequest(url, options, stage) {
    return readProviderJson(await fetchImpl(url, {
      ...options,
      redirect: 'error',
      signal: AbortSignal.timeout(20_000),
    }), stage);
  }

  async function exchangeToken(fields) {
    const token = await providerRequest('https://account.ely.by/api/oauth2/v1/token', {
      method: 'POST',
      headers: { 'content-type': 'application/x-www-form-urlencoded' },
      body: new URLSearchParams(fields),
    }, 'token');
    return normalizeToken(token);
  }

  async function fetchAccount(token) {
    const profile = await providerRequest('https://account.ely.by/api/account/v1/info', {
      headers: { authorization: `Bearer ${token.access_token}` },
    }, 'profile');
    return accountFrom(profile, token, now);
  }

  function limited(source, action, limit) {
    const key = action + ':' + source;
    const time = now();
    const item = rate.get(key);
    if (item && time < item.until) return ++item.count > limit;
    if (!item && rate.size >= 8192) {
      for (const [k, v] of rate) if (v.until <= time) rate.delete(k);
      if (rate.size >= 8192) return true;
    }
    rate.set(key, { count: 1, until: time + 60_000 });
    return false;
  }

  const server = createServer(async (req, res) => {
    try {
      const url = new URL(req.url, base);
      const source = sourceForRequest(req);
      // POST endpoints are called by the native launcher. Cross-site forms
      // must not be able to start sessions on behalf of a browser visitor.
      if (req.method === 'POST' && (req.headers.origin !== undefined
        || ['cross-site', 'same-site'].includes(req.headers['sec-fetch-site']))) {
        return sendJson(res, 403, { error: 'Доступ запрещён.' });
      }
      if (req.method === 'GET' && url.pathname === '/health') {
        return sendJson(res, 200, { ok: true, revision: SERVICE_REVISION });
      }
      if (req.method === 'GET' && url.pathname === '/assets/tektur.woff2') {
        res.writeHead(200, {
          'content-type': 'font/woff2',
          'content-length': TEKTUR_FONT.length,
          'cache-control': 'public, max-age=31536000, immutable',
          'x-content-type-options': 'nosniff',
        });
        return res.end(TEKTUR_FONT);
      }
      if (req.method === 'GET' && url.pathname === '/') {
        return sendPage(res, null);
      }

      if (req.method === 'POST' && url.pathname === '/v1/elyby/start') {
        if (limited(source, 'start', 30)) return sendJson(res, 429, { error: 'Слишком много запросов.' });
        if (sessions.size >= MAX_ACTIVE_SESSIONS || (activeBySource.get(source) ?? 0) >= 24) clearExpired();
        if (sessions.size >= MAX_ACTIVE_SESSIONS
          || (activeBySource.get(source) ?? 0) >= 24) {
          return sendJson(res, 429, { error: 'Слишком много запросов. Попробуйте позже.' });
        }
        const sessionId = randomToken();
        const pollToken = randomToken();
        const state = randomToken();
        byState.set(state, sessionId);
        activeBySource.set(source, (activeBySource.get(source) ?? 0) + 1);
        sessions.set(sessionId, { pollToken, state, source, expires: now() + SESSION_LIFETIME_MS, status: 'pending' });
        const authorize = new URL('https://account.ely.by/oauth2/v1');
        authorize.searchParams.set('client_id', clientId);
        authorize.searchParams.set('redirect_uri', callback.href);
        authorize.searchParams.set('response_type', 'code');
        authorize.searchParams.set('scope', SCOPE);
        authorize.searchParams.set('state', state);
        return sendJson(res, 200, {
          authorization_url: authorize.href,
          session_id: sessionId,
          poll_token: pollToken,
          expires_in: SESSION_LIFETIME_MS / 1000,
        });
      }

      const statusMatch = url.pathname.match(/^\/v1\/elyby\/status\/([A-Za-z0-9_-]{20,100})$/);
      if (req.method === 'GET' && statusMatch) {
        if (limited(source, 'status', 720)) return sendJson(res, 429, { error: 'Слишком много запросов.' });
        const session = sessions.get(statusMatch[1]);
        if (!session || session.expires <= now()) {
          forgetSession(statusMatch[1]);
          return sendJson(res, 404, { error: 'Сессия входа истекла.' });
        }
        const bearer = req.headers.authorization?.match(/^Bearer ([A-Za-z0-9_-]{20,100})$/)?.[1];
        if (!bearer || bearer.length !== session.pollToken.length
          || !timingSafeEqual(Buffer.from(bearer), Buffer.from(session.pollToken))) {
          return sendJson(res, 403, { error: 'Доступ запрещён.' });
        }
        if (session.status === 'pending' || session.status === 'exchanging') {
          return sendJson(res, 202, { status: 'pending' });
        }
        forgetSession(statusMatch[1]);
        return session.status === 'complete'
          ? sendJson(res, 200, { status: 'complete', account: session.account })
          : sendJson(res, 400, { status: 'error', error: session.error });
      }

      if (req.method === 'GET' && url.pathname === callback.pathname) {
        if (limited(source, 'callback', 60)) return sendJson(res, 429, { error: 'Слишком много запросов.' });
        const state = url.searchParams.getAll('state');
        const entry = sessions.get(byState.get(state[0]));
        if (state.length !== 1 || !entry || entry.expires <= now() || entry.status !== 'pending') {
          return sendPage(res, false, 'Сессия входа истекла или уже использована. Начните вход заново в ChillLauncher.');
        }
        byState.delete(state[0]);
        const errors = url.searchParams.getAll('error');
        if (errors.length) {
          entry.status = 'error';
          entry.error = errors[0] === 'access_denied' ? 'Вход отменён в браузере.' : 'Ely.by отклонил вход.';
          return sendPage(res, false, entry.error);
        }
        const codes = url.searchParams.getAll('code');
        if (codes.length !== 1 || !codes[0] || codes[0].length > 4096) {
          entry.status = 'error';
          entry.error = 'Ely.by не вернул код авторизации.';
          return sendPage(res, false, entry.error);
        }
        entry.status = 'exchanging';
        let stage = 'token';
        try {
          const token = await exchangeToken({
            client_id: clientId,
            client_secret: clientSecret,
            redirect_uri: callback.href,
            grant_type: 'authorization_code',
            code: codes[0],
          });
          stage = 'profile';
          entry.account = await fetchAccount(token);
          entry.status = 'complete';
          return sendPage(res, true);
        } catch (error) {
          entry.status = 'error';
          entry.error = loginFailure(error, stage);
          console.error('Ely.by sign-in failed', {
            stage,
            status: error instanceof ProviderResponseError ? error.status : null,
            code: error instanceof ProviderResponseError ? error.code : null,
            kind: error?.constructor?.name || 'Unknown',
            fields: error instanceof TokenValidationError ? error.fields : null,
            types: error instanceof TokenValidationError ? error.types : null,
          });
          return sendPage(res, false, entry.error);
        }
      }

      if (req.method === 'POST' && url.pathname === '/v1/elyby/refresh') {
        if (limited(source, 'refresh', 30)) return sendJson(res, 429, { error: 'Слишком много запросов. Попробуйте позже.' });
        let body;
        try { body = JSON.parse(await readBody(req)); } catch { return sendJson(res, 400, { error: 'Некорректный запрос.' }); }
        if (!body || typeof body !== 'object' || typeof body.refresh_token !== 'string' || !body.refresh_token || body.refresh_token.length > 16 * 1024) {
          return sendJson(res, 400, { error: 'Некорректный токен обновления.' });
        }
        try {
          const token = await exchangeToken({
            client_id: clientId,
            client_secret: clientSecret,
            scope: SCOPE,
            refresh_token: body.refresh_token,
            grant_type: 'refresh_token',
          });
          // Ely.by may omit refresh_token in a refresh response. Keep the
          // original token so the launcher can refresh again later.
          token.refresh_token ??= body.refresh_token;
          return sendJson(res, 200, { account: await fetchAccount(token) });
        } catch {
          return sendJson(res, 401, { error: 'Не удалось обновить сессию Ely.by. Войдите снова.' });
        }
      }

      return sendJson(res, 404, { error: 'Не найдено.' });
    } catch {
      return sendJson(res, 500, { error: 'Ошибка сервиса авторизации.' });
    }
  });

  function clearExpired() {
    for (const [id, session] of sessions) if (session.expires <= now()) forgetSession(id);
    for (const [ip, item] of rate) if (item.until <= now()) rate.delete(ip);
  }
  const cleanup = setInterval(clearExpired, 60_000);
  cleanup.unref();
  server.on('close', () => clearInterval(cleanup));
  return server;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const server = createAuthServer({
    clientId: process.env.ELYBY_CLIENT_ID,
    clientSecret: process.env.ELYBY_CLIENT_SECRET,
    publicBaseUrl: process.env.PUBLIC_BASE_URL,
  });
  const port = Number(process.env.PORT || 8787);
  if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error('Invalid PORT');
  server.listen(port, '127.0.0.1', () => {
    console.log(`ChillLauncher auth service ${SERVICE_REVISION} listening on 127.0.0.1:${port}`);
  });
}
