// Run only on the VPS with the service EnvironmentFile loaded. Prints no
// credentials, access tokens, refresh tokens, authorization codes, or bodies.
const clientId = process.env.ELYBY_CLIENT_ID;
const clientSecret = process.env.ELYBY_CLIENT_SECRET;
const publicBaseUrl = process.env.PUBLIC_BASE_URL;
if (!clientId || !clientSecret || !publicBaseUrl) {
  throw new Error('Required auth service environment variables are missing');
}

const callback = new URL('/v1/elyby/callback', publicBaseUrl);
const response = await fetch('https://account.ely.by/api/oauth2/v1/token', {
  method: 'POST',
  headers: { 'content-type': 'application/x-www-form-urlencoded' },
  body: new URLSearchParams({
    client_id: clientId,
    client_secret: clientSecret,
    redirect_uri: callback.href,
    grant_type: 'authorization_code',
    code: 'chilllauncher-diagnostic-code-that-was-never-issued',
  }),
  redirect: 'error',
  signal: AbortSignal.timeout(15_000),
});

const raw = await response.text();
let parsed;
try { parsed = JSON.parse(raw); } catch { parsed = null; }
const safeError = typeof parsed?.error === 'string' && /^[a-z_]{1,40}$/.test(parsed.error)
  ? parsed.error : null;
console.log(JSON.stringify({
  status: response.status,
  content_type: response.headers.get('content-type')?.split(';')[0] ?? null,
  error: safeError,
  json_fields: parsed && typeof parsed === 'object' && !Array.isArray(parsed)
    ? Object.keys(parsed).filter((key) => /^[a-z_]{1,40}$/.test(key)).sort()
    : null,
}));
