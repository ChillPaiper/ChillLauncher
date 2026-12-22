import assert from 'node:assert/strict';
import { once } from 'node:events';
import { test } from 'node:test';
import { createAuthServer, sourceForRequest } from './server.mjs';

test('only the local proxy can supply one verified address for a quota', () => {
  const source = (remoteAddress, forwarded) => sourceForRequest({
    socket: { remoteAddress }, headers: { 'x-forwarded-for': forwarded },
  });
  assert.equal(source('::ffff:127.0.0.1', '::ffff:192.0.2.1'), '192.0.2.1');
  assert.equal(source('192.0.2.2', '192.0.2.3'), '192.0.2.2');
  assert.equal(source('127.0.0.1', 'invalid'), '127.0.0.1');
  assert.equal(source('127.0.0.1', '192.0.2.3, 192.0.2.4'), '127.0.0.1');
  assert.equal(source('::1', '2001:db8:1::1'), source('::1', '2001:db8:1::ffff'));
  assert.notEqual(source('::1', '2001:db8:1::1'), source('::1', '2001:db8:2::1'));
});

test('browser sign-in keeps the Ely.by client secret on the server', async () => {
  const requests = [];
  const fakeFetch = async (url, options) => {
    requests.push({ url, options });
    if (url.endsWith('/token')) {
      const token = {
        access_token: 'access-from-ely',
        token_type: 'Bearer',
        expires_in: options.body.get('grant_type') === 'refresh_token' ? '3600' : 2_147_483_647,
      };
      if (options.body.get('grant_type') !== 'refresh_token') token.refresh_token = 'refresh-from-ely';
      return new Response(JSON.stringify(token), { status: 200, headers: { 'content-type': 'application/json' } });
    }
    return new Response(JSON.stringify({
      uuid: 'ffc8fdc9-5824-509e-8a57-c99b940fb996',
      username: 'ChillPaiper',
    }), { status: 200, headers: { 'content-type': 'application/json' } });
  };
  const server = createAuthServer({
    clientId: 'chill-launcher',
    clientSecret: 'private-secret',
    publicBaseUrl: 'https://auth.chillpaiper.ru',
    fetchImpl: fakeFetch,
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const localBase = `http://127.0.0.1:${server.address().port}`;
  try {
    const health = await (await fetch(`${localBase}/health`)).json();
    assert.equal(health.ok, true);
    assert.equal(health.revision, '2026-09-24-brand-refresh');
    const landing = await fetch(`${localBase}/`);
    assert.equal(landing.status, 200);
    assert.match(landing.headers.get('content-security-policy'), /frame-ancestors 'none'/);
    const form = await fetch(`${localBase}/v1/elyby/start`, {
      method: 'POST', headers: { origin: 'https://example.net' },
    });
    assert.equal(form.status, 403);
    assert.match(await landing.text(), /brand-mark|data:image\/png;base64/);
    const started = await fetch(`${localBase}/v1/elyby/start`, { method: 'POST' });
    assert.equal(started.status, 200);
    const session = await started.json();
    const authorize = new URL(session.authorization_url);
    assert.equal(authorize.origin, 'https://account.ely.by');
    assert.equal(authorize.searchParams.get('redirect_uri'), 'https://auth.chillpaiper.ru/v1/elyby/callback');
    assert.ok(!session.authorization_url.includes('private-secret'));

    const wrongPoll = await fetch(`${localBase}/v1/elyby/status/${session.session_id}`, {
      headers: { authorization: 'Bearer wrong-token-that-is-long-enough' },
    });
    assert.equal(wrongPoll.status, 403);

    const forgedCallback = await fetch(`${localBase}/v1/elyby/callback?code=stolen&state=wrong-state`);
    assert.equal(forgedCallback.status, 400);
    assert.equal((await fetch(`${localBase}/v1/elyby/status/${session.session_id}`, {
      headers: { authorization: `Bearer ${session.poll_token}` },
    })).status, 202);

    const callback = await fetch(`${localBase}/v1/elyby/callback?code=code-from-ely&state=${authorize.searchParams.get('state')}`);
    assert.equal(callback.status, 200);
    assert.match(await callback.text(), /Вход подтверждён/);
    const tokenRequest = requests.find(item => item.url.endsWith('/token'));
    assert.equal(tokenRequest.options.body.get('client_secret'), 'private-secret');

    const complete = await fetch(`${localBase}/v1/elyby/status/${session.session_id}`, {
      headers: { authorization: `Bearer ${session.poll_token}` },
    });
    assert.equal(complete.status, 200);
    const result = await complete.json();
    assert.equal(result.account.username, 'ChillPaiper');
    assert.equal(result.account.access_token, 'access-from-ely');
    assert.equal(result.account.skin_source, 'elyby');
    assert.ok(result.account.expires_at > Math.floor(Date.now() / 1000));
    assert.ok(result.account.expires_at <= Math.floor(Date.now() / 1000) + 86_400);
    assert.equal((await fetch(`${localBase}/v1/elyby/status/${session.session_id}`, {
      headers: { authorization: `Bearer ${session.poll_token}` },
    })).status, 404);

    const refreshed = await fetch(`${localBase}/v1/elyby/refresh`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ refresh_token: 'refresh-from-ely' }),
    });
    assert.equal(refreshed.status, 200);
    const refreshedAccount = (await refreshed.json()).account;
    assert.equal(refreshedAccount.access_token, 'access-from-ely');
    assert.equal(refreshedAccount.refresh_token, 'refresh-from-ely');
    assert.ok(refreshedAccount.expires_at <= Math.floor(Date.now() / 1000) + 3600);
    assert.ok(requests.some(item => item.url.endsWith('/token')
      && item.options.body.get('grant_type') === 'refresh_token'));
  } finally {
    server.close();
    await once(server, 'close');
  }
});

test('invalid Ely.by client shows a useful error without exposing credentials', async () => {
  const server = createAuthServer({
    clientId: 'chill-launcher',
    clientSecret: 'private-secret',
    publicBaseUrl: 'https://auth.chillpaiper.ru',
    fetchImpl: async () => new Response(JSON.stringify({
      error: 'invalid_client',
      error_description: 'private-secret must never be shown',
    }), { status: 401, headers: { 'content-type': 'application/json' } }),
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const localBase = `http://127.0.0.1:${server.address().port}`;
  try {
    const session = await (await fetch(`${localBase}/v1/elyby/start`, { method: 'POST' })).json();
    const state = new URL(session.authorization_url).searchParams.get('state');
    const callback = await fetch(`${localBase}/v1/elyby/callback?code=code-from-ely&state=${state}`);
    const page = await callback.text();
    assert.equal(callback.status, 400);
    assert.match(page, /Client ID, Client Secret/);
    assert.ok(!page.includes('private-secret'));
    const status = await fetch(`${localBase}/v1/elyby/status/${session.session_id}`, {
      headers: { authorization: `Bearer ${session.poll_token}` },
    });
    assert.equal(status.status, 400);
    const result = await status.json();
    assert.match(result.error, /Client ID, Client Secret/);
    assert.ok(!JSON.stringify(result).includes('private-secret'));
  } finally {
    server.close();
    await once(server, 'close');
  }
});
