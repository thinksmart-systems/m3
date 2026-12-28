import assert from 'node:assert/strict'
import test from 'node:test'

import worker from '../worker/index.js'

const STABLE_MANIFEST = JSON.stringify({
  schema_version: 1,
  product: 'm3',
  channel: 'stable',
  version: '0.6.2',
  tag: 'v0.6.2',
})

const BETA_MANIFEST = JSON.stringify({
  schema_version: 1,
  product: 'm3',
  channel: 'beta',
  version: '0.6.3-beta.20261226.176',
  tag: 'beta',
})

function createMockCache() {
  const entries = new Map()
  return {
    entries,
    async match(request) {
      if (request.method !== 'GET') return undefined
      const stored = entries.get(request.url)
      if (!stored) return undefined
      return new Response(stored.body, { status: stored.status, headers: new Headers(stored.headers) })
    },
    async put(request, response) {
      if (request.method !== 'GET') {
        throw new TypeError('Cache API only supports GET requests')
      }
      const body = await response.text()
      entries.set(request.url, {
        status: response.status,
        headers: new Headers(response.headers),
        body,
      })
    },
  }
}

function createHarness({ startTime = 1_700_000_000_000, upstreamHandler }) {
  const cache = createMockCache()
  const upstreamCalls = []
  let now = startTime

  const origFetch = globalThis.fetch
  const origCaches = Object.getOwnPropertyDescriptor(globalThis, 'caches')
  const origDateNow = Date.now

  globalThis.fetch = async (input, init) => {
    const url = typeof input === 'string' ? input : input.url
    const method = init?.method ?? (typeof input === 'string' ? 'GET' : input.method)
    upstreamCalls.push({ url, method, headers: init?.headers })
    return upstreamHandler({ url, method, callIndex: upstreamCalls.length })
  }
  Object.defineProperty(globalThis, 'caches', {
    configurable: true,
    writable: true,
    value: { default: cache },
  })
  Date.now = () => now

  return {
    cache,
    upstreamCalls,
    advanceSeconds(seconds) {
      now += seconds * 1000
    },
    restore() {
      globalThis.fetch = origFetch
      if (origCaches) {
        Object.defineProperty(globalThis, 'caches', origCaches)
      } else {
        delete globalThis.caches
      }
      Date.now = origDateNow
    },
  }
}

const dummyEnv = {
  ASSETS: {
    async fetch() {
      return new Response('asset', { status: 200 })
    },
  },
}

test('GET /latest.json caches by canonical GET URL for 300s and serves hits without upstream fetch', async () => {
  const harness = createHarness({
    upstreamHandler: () =>
      new Response(STABLE_MANIFEST, {
        status: 200,
        headers: { 'content-type': 'application/json' },
      }),
  })
  try {
    const waitUntilPromises = []
    const ctx = { waitUntil: (p) => waitUntilPromises.push(p) }

    const first = await worker.fetch(new Request('https://m3.thinksmart.systems/latest.json?v=1'), dummyEnv, ctx)
    await Promise.all(waitUntilPromises)

    assert.equal(first.status, 200)
    assert.equal(first.headers.get('x-m3-cache'), 'MISS')
    assert.equal(first.headers.get('cache-control'), 'public, max-age=300')
    assert.equal(first.headers.get('x-m3-cached-at'), null)
    assert.equal(await first.text(), STABLE_MANIFEST)
    assert.equal(harness.upstreamCalls.length, 1)
    assert.equal(
      harness.upstreamCalls[0].url,
      'https://github.com/thinksmart-systems/m3/releases/latest/download/latest.json',
    )
    assert.equal(harness.cache.entries.has('https://m3.thinksmart.systems/latest.json'), true)

    harness.advanceSeconds(120)
    const second = await worker.fetch(new Request('https://m3.thinksmart.systems/latest.json?other=2'), dummyEnv, ctx)
    assert.equal(second.status, 200)
    assert.equal(second.headers.get('x-m3-cache'), 'HIT')
    assert.equal(second.headers.get('cache-control'), 'public, max-age=180')
    assert.equal(await second.text(), STABLE_MANIFEST)
    assert.equal(harness.upstreamCalls.length, 1)
  } finally {
    harness.restore()
  }
})

test('GET /beta.json uses 60s TTL and refreshes from upstream after expiry', async () => {
  const updatedBeta = JSON.stringify({
    schema_version: 1,
    product: 'm3',
    channel: 'beta',
    version: '0.6.3-beta.20261228.177',
    tag: 'beta',
  })
  const harness = createHarness({
    upstreamHandler: ({ callIndex }) =>
      new Response(callIndex === 1 ? BETA_MANIFEST : updatedBeta, {
        status: 200,
        headers: { 'content-type': 'application/json' },
      }),
  })
  try {
    const first = await worker.fetch(new Request('https://m3.thinksmart.systems/beta.json'), dummyEnv)
    assert.equal(first.status, 200)
    assert.equal(first.headers.get('x-m3-cache'), 'MISS')
    assert.equal(first.headers.get('cache-control'), 'public, max-age=60')
    assert.equal(await first.text(), BETA_MANIFEST)
    assert.equal(
      harness.upstreamCalls[0].url,
      'https://github.com/thinksmart-systems/m3/releases/download/beta/latest.json',
    )

    harness.advanceSeconds(59)
    const hit = await worker.fetch(new Request('https://m3.thinksmart.systems/beta.json'), dummyEnv)
    assert.equal(hit.headers.get('x-m3-cache'), 'HIT')
    assert.equal(harness.upstreamCalls.length, 1)

    harness.advanceSeconds(2)
    const refreshed = await worker.fetch(new Request('https://m3.thinksmart.systems/beta.json'), dummyEnv)
    assert.equal(refreshed.status, 200)
    assert.equal(refreshed.headers.get('x-m3-cache'), 'MISS')
    assert.equal(await refreshed.text(), updatedBeta)
    assert.equal(harness.upstreamCalls.length, 2)
  } finally {
    harness.restore()
  }
})

test('HEAD /latest.json warms edge cache via GET and serves empty body on miss and hit', async () => {
  const harness = createHarness({
    upstreamHandler: () =>
      new Response(STABLE_MANIFEST, {
        status: 200,
        headers: { 'content-type': 'application/json' },
      }),
  })
  try {
    const headMiss = await worker.fetch(
      new Request('https://m3.thinksmart.systems/latest.json', { method: 'HEAD' }),
      dummyEnv,
    )
    assert.equal(headMiss.status, 200)
    assert.equal(headMiss.headers.get('x-m3-cache'), 'MISS')
    assert.equal(headMiss.headers.get('content-type'), 'application/json; charset=utf-8')
    assert.equal(await headMiss.text(), '')
    assert.equal(harness.upstreamCalls.length, 1)
    assert.equal(harness.upstreamCalls[0].method, 'GET')

    const headHit = await worker.fetch(
      new Request('https://m3.thinksmart.systems/latest.json', { method: 'HEAD' }),
      dummyEnv,
    )
    assert.equal(headHit.status, 200)
    assert.equal(headHit.headers.get('x-m3-cache'), 'HIT')
    assert.equal(await headHit.text(), '')
    assert.equal(harness.upstreamCalls.length, 1)

    const getHit = await worker.fetch(new Request('https://m3.thinksmart.systems/latest.json'), dummyEnv)
    assert.equal(getHit.status, 200)
    assert.equal(getHit.headers.get('x-m3-cache'), 'HIT')
    assert.equal(await getHit.text(), STABLE_MANIFEST)
    assert.equal(harness.upstreamCalls.length, 1)
  } finally {
    harness.restore()
  }
})

test('serves stale cached manifest on upstream 429, 5xx, and network errors for GET and HEAD', async () => {
  let mode = 'ok'
  const harness = createHarness({
    upstreamHandler: () => {
      if (mode === 'ok') {
        return new Response(STABLE_MANIFEST, {
          status: 200,
          headers: { 'content-type': 'application/json' },
        })
      }
      if (mode === '429') return new Response('rate limited', { status: 429 })
      if (mode === '503') return new Response('unavailable', { status: 503 })
      if (mode === '404') return new Response('not found', { status: 404 })
      if (mode === 'invalid-json') return new Response('<html>oops</html>', { status: 200 })
      throw new Error('network failure')
    },
  })
  try {
    const initial = await worker.fetch(new Request('https://m3.thinksmart.systems/latest.json'), dummyEnv)
    assert.equal(initial.status, 200)
    assert.equal(await initial.text(), STABLE_MANIFEST)

    harness.advanceSeconds(305)

    mode = '429'
    const on429 = await worker.fetch(new Request('https://m3.thinksmart.systems/latest.json'), dummyEnv)
    assert.equal(on429.status, 200)
    assert.equal(on429.headers.get('x-m3-cache'), 'STALE')
    assert.equal(on429.headers.get('cache-control'), 'public, max-age=60')
    assert.equal(await on429.text(), STABLE_MANIFEST)

    mode = '503'
    const on503Head = await worker.fetch(
      new Request('https://m3.thinksmart.systems/latest.json', { method: 'HEAD' }),
      dummyEnv,
    )
    assert.equal(on503Head.status, 200)
    assert.equal(on503Head.headers.get('x-m3-cache'), 'STALE')
    assert.equal(await on503Head.text(), '')

    mode = 'network'
    const onNetwork = await worker.fetch(new Request('https://m3.thinksmart.systems/latest.json'), dummyEnv)
    assert.equal(onNetwork.status, 200)
    assert.equal(onNetwork.headers.get('x-m3-cache'), 'STALE')
    assert.equal(await onNetwork.text(), STABLE_MANIFEST)

    mode = 'invalid-json'
    const onInvalidJson = await worker.fetch(new Request('https://m3.thinksmart.systems/latest.json'), dummyEnv)
    assert.equal(onInvalidJson.status, 200)
    assert.equal(onInvalidJson.headers.get('x-m3-cache'), 'STALE')
    assert.equal(await onInvalidJson.text(), STABLE_MANIFEST)

    mode = '404'
    const on404 = await worker.fetch(new Request('https://m3.thinksmart.systems/latest.json'), dummyEnv)
    assert.equal(on404.status, 404)
    assert.equal((await on404.json()).error, 'release_not_found')
  } finally {
    harness.restore()
  }
})

test('returns 502 on cold-cache 429, 404 on missing release, and 405 on unsupported method', async () => {
  let status = 429
  const harness = createHarness({
    upstreamHandler: () => new Response('error', { status }),
  })
  try {
    const cold429 = await worker.fetch(new Request('https://m3.thinksmart.systems/latest.json'), dummyEnv)
    assert.equal(cold429.status, 502)
    const body429 = await cold429.json()
    assert.equal(body429.error, 'upstream_error')
    assert.equal(body429.upstream_status, 429)

    status = 404
    const missing = await worker.fetch(new Request('https://m3.thinksmart.systems/beta.json'), dummyEnv)
    assert.equal(missing.status, 404)
    assert.equal(missing.headers.get('cache-control'), 'public, max-age=60')
    const body404 = await missing.json()
    assert.equal(body404.error, 'release_not_found')

    const methodNotAllowed = await worker.fetch(
      new Request('https://m3.thinksmart.systems/latest.json', { method: 'POST' }),
      dummyEnv,
    )
    assert.equal(methodNotAllowed.status, 405)
    assert.equal(methodNotAllowed.headers.get('allow'), 'GET, HEAD')
  } finally {
    harness.restore()
  }
})
