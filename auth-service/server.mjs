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
    ? 'Чтобы войти через Ely.by, откройте ChillLauncher и выберите вход через браузер.'
    : ok
      ? 'Готово. Вернитесь в лаунчер — аккаунт появится там автоматически.'
      : failureMessage || 'Вернитесь в лаунчер и попробуйте войти ещё раз.';
  const status = isHome ? 'Сервис авторизации' : ok ? 'Аккаунт подключён' : 'Нужна повторная попытка';
  const symbol = isHome ? '↗' : ok ? '✓' : '!';
  const body = `<!doctype html>
<html lang="ru">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta name="theme-color" content="#19211e">
  <meta name="referrer" content="no-referrer">
  <link rel="icon" href="${BRAND_MARK}">
  <title>${title} · ChillLauncher</title>
  <style>
    :root{color-scheme:dark;font-family:"Segoe UI Variable Text","Segoe UI",system-ui,sans-serif}
    *{box-sizing:border-box}
    body{margin:0;min-height:100vh;display:grid;place-items:center;padding:24px;color:#f1f3ed;background:radial-gradient(circle at 52% 28%,#2c3735 0,transparent 42%),linear-gradient(145deg,#101715,#161e1a 55%,#111716)}
    body:before{content:"";position:fixed;inset:0;pointer-events:none;opacity:.38;background-image:linear-gradient(#ffffff06 1px,transparent 1px),linear-gradient(90deg,#ffffff06 1px,transparent 1px);background-size:44px 44px;mask-image:linear-gradient(to bottom,transparent,#000 28%,transparent 90%)}
    .shell{position:relative;width:min(100%,530px)}
    .brand{display:flex;align-items:center;gap:12px;margin:0 0 18px 6px;font-size:15px;font-weight:750;letter-spacing:.01em}
    .brand img{width:35px;height:35px;object-fit:contain}
    .card{overflow:hidden;border:1px solid #4a574d;border-radius:24px;background:#202a25;box-shadow:0 24px 80px #080e0b88,0 1px 0 #ffffff10 inset}
    .accent{height:4px;background:linear-gradient(90deg,#8fa894,#c3b4fa 65%,#778dcb)}
    .content{padding:35px clamp(25px,6vw,42px) 33px}
    .provider{display:inline-flex;align-items:center;gap:9px;margin-bottom:28px;padding:7px 11px;border:1px solid #495d51;border-radius:999px;background:#263a2f;color:#c9e0cb;font-size:12px;font-weight:700}
    .provider b{display:grid;place-items:center;width:17px;height:17px;border-radius:3px;background:#108367;color:#fff;font-size:12px}
    .status-icon{display:grid;place-items:center;width:56px;height:56px;margin-bottom:20px;border:1px solid #879d8b;border-radius:17px;background:#354b3d;color:#d2f0d7;font-size:27px;font-weight:800}
    .error .status-icon{border-color:#ad807b;background:#4a3532;color:#ffd2cd}
    .home .status-icon{border-color:#8d82ba;background:#38344d;color:#d5cafb}
    .eyebrow{margin:0 0 9px;color:#b5a8eb;font-size:11px;font-weight:800;letter-spacing:.13em;text-transform:uppercase}
    h1{margin:0 0 15px;font-size:clamp(27px,5vw,36px);line-height:1.16;letter-spacing:-.035em}
    .message{margin:0;color:#c5cec6;font-size:16px;line-height:1.6}
    .next{display:flex;gap:12px;align-items:flex-start;margin-top:28px;padding:17px 18px;border:1px solid #536153;border-radius:14px;background:#29362e;color:#dde8dc;font-size:13px;line-height:1.5}
    .next strong{flex:none;color:#c9baff}
    .error .next{border-color:#655350;background:#352b2a}
    .footer{display:flex;justify-content:space-between;gap:12px;padding:17px clamp(25px,6vw,42px);border-top:1px solid #3c483f;color:#9daa9e;font-size:11px}
    @media(max-width:420px){.footer{flex-direction:column;gap:4px}.content{padding-top:27px}}
  </style>
</head>
<body class="${isHome ? 'home' : ok ? 'success' : 'error'}">
  <main class="shell">
    <div class="brand"><img src="${BRAND_MARK}" alt=""><span>ChillLauncher</span></div>
    <section class="card" aria-labelledby="page-title">
      <div class="accent"></div>
      <div class="content">
        <div class="provider"><b>E</b><span>Ely.by</span></div>
        <div class="status-icon" aria-hidden="true">${symbol}</div>
        <p class="eyebrow">${status}</p>
        <h1 id="page-title">${title}</h1>
        <p class="message">${escapeHtml(message)}</p>
        <div class="next"><strong>01</strong><span>${ok === false ? 'Закройте эту вкладку и запустите вход заново в ChillLauncher.' : 'Откройте окно ChillLauncher. Продолжение входа происходит в приложении.'}</span></div>
      </div>
      <div class="footer"><span>ChillLauncher · защищённый вход</span><span>auth.chillpaiper.ru</span></div>
    </section>
  </main>
</body>
</html>`;
  res.writeHead(ok === false ? 400 : 200, {
    'content-type': 'text/html; charset=utf-8',
    'content-length': Buffer.byteLength(body),
    'content-security-policy': "default-src 'none'; style-src 'unsafe-inline'; img-src data:",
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

  function limited(req) {
    const ip = req.headers['x-forwarded-for']?.split(',')[0]?.trim() || req.socket.remoteAddress || 'unknown';
    const current = rate.get(ip);
    const next = current && current.until > now() ? current : { count: 0, until: now() + 60_000 };
    next.count += 1;
    rate.set(ip, next);
    return next.count > 30;
  }

  const server = createServer(async (req, res) => {
    try {
      const url = new URL(req.url, base);
      if (req.method === 'GET' && url.pathname === '/health') {
        return sendJson(res, 200, { ok: true, revision: SERVICE_REVISION });
      }
      if (req.method === 'GET' && url.pathname === '/') {
        return sendPage(res, null);
      }

      if (req.method === 'POST' && url.pathname === '/v1/elyby/start') {
        if (limited(req) || sessions.size >= MAX_ACTIVE_SESSIONS) {
          return sendJson(res, 429, { error: 'Слишком много запросов. Попробуйте позже.' });
        }
        const sessionId = randomToken();
        const pollToken = randomToken();
        const state = randomToken();
        sessions.set(sessionId, { pollToken, state, expires: now() + SESSION_LIFETIME_MS, status: 'pending' });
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
        const session = sessions.get(statusMatch[1]);
        if (!session || session.expires <= now()) {
          sessions.delete(statusMatch[1]);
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
        sessions.delete(statusMatch[1]);
        return session.status === 'complete'
          ? sendJson(res, 200, { status: 'complete', account: session.account })
          : sendJson(res, 400, { status: 'error', error: session.error });
      }

      if (req.method === 'GET' && url.pathname === callback.pathname) {
        const state = url.searchParams.getAll('state');
        const entry = [...sessions.values()].find(item => item.state === state[0] && item.expires > now());
        if (state.length !== 1 || !entry || entry.status !== 'pending') {
          return sendPage(res, false, 'Сессия входа истекла или уже использована. Начните вход заново в ChillLauncher.');
        }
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
        if (limited(req)) return sendJson(res, 429, { error: 'Слишком много запросов. Попробуйте позже.' });
        let body;
        try { body = JSON.parse(await readBody(req)); } catch { return sendJson(res, 400, { error: 'Некорректный запрос.' }); }
        if (typeof body.refresh_token !== 'string' || !body.refresh_token || body.refresh_token.length > 16 * 1024) {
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

  const cleanup = setInterval(() => {
    for (const [id, session] of sessions) if (session.expires <= now()) sessions.delete(id);
    for (const [ip, item] of rate) if (item.until <= now()) rate.delete(ip);
  }, 60_000);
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
