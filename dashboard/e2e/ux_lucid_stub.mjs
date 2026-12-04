// A stand-in for LUCID's private control API for end-to-end tests.
//
// It never touches the real AI engine. It writes the control token file the
// service reads, answers the documented routes with the documented shapes,
// and remembers the changes it was asked to make so the page can reload and
// show them.

import { createServer } from 'node:http'
import { writeFileSync } from 'node:fs'

const TOKEN = 'e2e-lucid-control-token'
const PORT = Number(process.env.TC_STUB_PORT ?? '8199')
const TOKEN_FILE = process.argv[2]

if (!TOKEN_FILE) {
  console.error('usage: node e2e/lucid-stub.mjs <token-file>')
  process.exit(2)
}
writeFileSync(TOKEN_FILE, TOKEN)

const state = {
  manualPause: false,
  autoPauseOnBattery: true,
  thermalLimitC: 75,
  serveModelContent: false,
  clusterEnabled: true,
  helperBudgetBytes: null,
  modelDirs: [],
  provided: new Set(),
  lastPlan: null,
}

const MODELS = [
  {
    id: 'phi4-mini',
    name: 'phi4-mini',
    cid: '3c168af1dea0a414299c7d9077e100ac763370e5a98b3c53801a958a47f0a5db',
    source: 'local',
    size_bytes: 2491874624,
    quantization: null,
    peer_count: 1,
    on_device: true,
    available_locally: true,
    providing: false,
    can_request: true,
    fits_hardware: true,
    local_path: null,
  },
  {
    id: 'gemma4:12b',
    name: 'gemma4:12b',
    cid: null,
    source: 'ollama',
    size_bytes: 7381383680,
    quantization: null,
    peer_count: 0,
    on_device: true,
    available_locally: false,
    providing: false,
    can_request: false,
    fits_hardware: true,
    local_path: 'C:\\models\\gemma4-12b.gguf',
  },
]

function hardware() {
  return {
    arch: 'x86_64',
    device_name: 'Halo',
    os: 'windows',
    gpu_name: 'AMD Radeon(TM) 8060S Graphics',
    gpu_backend: 'vulkan',
    gpu_count: 1,
    cpu_cores: 32,
    total_memory_bytes: 68528967680,
    available_memory_bytes: 17953435648,
    free_disk_bytes: 202282487808,
  }
}

function status() {
  return {
    state: 'connected',
    peer_count: 1,
    active_path: 'direct',
    model_count: 1,
    enrollment: { state: 'idle', message: '' },
    onboarding_completed: false,
    providing_enabled: true,
    cluster_enabled: state.clusterEnabled,
    providing_models: [...state.provided],
    paused_reason: state.manualPause ? 'paused by staff' : null,
    policy: {
      manual_pause: state.manualPause,
      auto_pause_on_battery: state.autoPauseOnBattery,
      thermal_limit_c: state.thermalLimitC,
      max_concurrent_remote_jobs: 4,
    },
  }
}

function peers() {
  return {
    peer_count: 1,
    active_path: 'direct',
    nat: 'private',
    peers: [{ peer_id: '12D3KooWTESTPEER', path: 'direct', authorized: false }],
  }
}

function models() {
  return {
    models: MODELS.map((model) => ({ ...model, providing: state.provided.has(model.name) })),
    model_dirs: state.modelDirs,
    providing_enabled: true,
    onboarding_completed: false,
  }
}

function cluster() {
  return {
    cluster_enabled: state.clusterEnabled,
    cluster_rpc_peers: [],
    cluster_tensor_split: null,
    cluster_helper_budget_bytes: state.helperBudgetBytes,
    cluster_auto_split: true,
    cluster_slice_overrides: {},
    quorum: [
      {
        model: 'gemma4:12b',
        model_cid: '00'.repeat(32),
        ctx_size: 4096,
        required_slices: 2,
        online_slices: 1,
        state: 'waiting',
        reason: 'one helper is offline',
        slice_bytes: 3690691840,
        local_slices: 1,
        helpers: [{ label: 'Helper 1', slices: 1, backend: 'vulkan', status: 'stale' }],
      },
    ],
    active_rpc_offload: false,
    shard_stage_bridge_configured: true,
    trust_tier: 'trusted-circle',
    trust_label: 'trusted-circle-sharded',
    untrusted_sharding_allowed: false,
    local_node: {
      peer_id: '12D3KooWLOCALHOST',
      verifying_key_hex: '11'.repeat(32),
      device_name: 'Halo',
      available_memory_bytes: 53687091200,
      backend: 'vulkan',
      summary: 'AMD Radeon',
    },
    connected_peers: [
      { peer_id: '12D3KooWTESTPEER', path: 'direct', authorized: true },
    ],
    enrolled_peers: [],
    models: [],
  }
}


/** Sample answers for the UX screenshot tour (prompt keyword chooses one). */
function uxAnswer(prompt) {
  const text = prompt.toLowerCase()
  if (text.includes('long')) {
    return [
      'Here is a longer answer about the library schedule.',
      '',
      'The library is open Monday through Thursday from 9 in the morning until 8 in the evening, and on Friday and Saturday from 9 until 5. On Sunday we are closed. The book drop by the north door is always open, so you can return items any time.',
      '',
      'If you are looking for a quiet place to work, the reading room on the second floor has twelve tables, power outlets at every seat, and a view of the park. The meeting room can be reserved for up to two hours at a time by calling the front desk.',
      '',
      "Children's story time is on Tuesday and Thursday mornings at 10:30 in the community room. Registration is not required, and a caregiver must stay with children under six. The summer reading program starts on the first Monday in June.",
      '',
      'If you need help with a research question, a librarian can sit with you for up to thirty minutes. You can ask at the desk or send a message through this page.',
      '',
      'Let me know if you would like the address, bus routes, or the phone number for the front desk.',
    ].join('\n')
  }
  if (text.includes('table') || text.includes('hours')) {
    return [
      'Here are the library hours and services.',
      '',
      '| Day | Open | Close |',
      '| --- | --- | --- |',
      '| Monday to Thursday | 9:00 AM | 8:00 PM |',
      '| Friday and Saturday | 9:00 AM | 5:00 PM |',
      '| Sunday | Closed | Closed |',
      '',
      '### What you can do here',
      '',
      '- Borrow books, audiobooks and museum passes',
      '- Use a computer or print a page',
      '- Reserve the meeting room',
      '- Ask a librarian for help with research',
      '',
      'To renew a book, sign in to your account or call the front desk at 555-0142.',
    ].join('\n')
  }
  if (text.includes('markdown')) {
    return [
      'Here you go:',
      '',
      '1. Open the library catalog.',
      '2. Search for the title or the author.',
      '3. Choose **Place a hold** and pick a pickup library.',
      '',
      '```js',
      "const hold = await catalog.placeHold('The Overstory')",
      'console.log(hold.readyBy)',
      '```',
      '',
      'That is the markdown you asked for.',
    ].join('\n')
  }
  return 'The library is open Monday to Thursday from 9 to 8, and Friday and Saturday from 9 to 5.'
}

function send(res, statusCode, body) {
  const text = JSON.stringify(body)
  res.writeHead(statusCode, {
    'content-type': 'application/json',
    'cache-control': 'no-store',
    'content-length': Buffer.byteLength(text),
  })
  res.end(text)
}

function readBody(req) {
  return new Promise((resolve) => {
    let raw = ''
    req.on('data', (chunk) => {
      raw += chunk
    })
    req.on('end', () => {
      try {
        resolve(raw ? JSON.parse(raw) : {})
      } catch {
        resolve({})
      }
    })
  })
}

const server = createServer(async (req, res) => {
  const path = new URL(req.url, 'http://127.0.0.1').pathname
  if (path === '/health') {
    send(res, 200, { ok: true })
    return
  }
  if (path.startsWith('/api/lucid/') && req.headers.authorization !== `Bearer ${TOKEN}`) {
    send(res, 401, { error: 'bad token' })
    return
  }
  const body = await readBody(req)

  // The inference surface the router and chats use (OpenAI-compatible).
  if (req.method === 'GET' && path === '/v1/models') {
    return send(res, 200, {
      object: 'list',
      data: [{ id: 'phi4-mini:latest', object: 'model', owned_by: 'stub' }],
    })
  }
  if (req.method === 'POST' && path === '/v1/chat/completions') {
    const answer =
      uxAnswer(Array.isArray(body.messages) ? String(body.messages.filter((m) => m.role === 'user').at(-1)?.content ?? '') : '')
    if (body.stream === false) {
      res.writeHead(200, {
        'content-type': 'application/json',
        'cache-control': 'no-store',
        'x-lucid-routed-via': 'local',
        'x-lucid-trust-label': 'local',
        'x-lucid-receipt-verified': 'true',
        'x-phase-receipt': 'c3R1Yi1yZWNlaXB0',
      })
      res.end(
        JSON.stringify({
          id: 'chatcmpl-stub',
          object: 'chat.completion',
          model: 'phi4-mini:latest',
          choices: [
            {
              index: 0,
              message: { role: 'assistant', content: answer },
              finish_reason: 'stop',
            },
          ],
          usage: { prompt_tokens: 12, completion_tokens: 20 },
        }),
      )
      return
    }
    const chunk = (delta, finish) =>
      `data: ${JSON.stringify({
        id: 'chatcmpl-stub',
        object: 'chat.completion.chunk',
        model: 'phi4-mini:latest',
        choices: [{ index: 0, delta, finish_reason: finish ?? null }],
      })}\n\n`
    const stream =
      chunk({ role: 'assistant', content: answer }) +
      `data: ${JSON.stringify({
        id: 'chatcmpl-stub',
        object: 'chat.completion.chunk',
        model: 'phi4-mini:latest',
        choices: [],
        usage: { prompt_tokens: 12, completion_tokens: 20 },
      })}\n\n` +
      'data: [DONE]\n\n'
    res.writeHead(200, {
      'content-type': 'text/event-stream',
      'cache-control': 'no-store',
      'x-lucid-routed-via': 'local',
      'x-lucid-trust-label': 'local',
      'x-lucid-receipt-verified': 'true',
      'x-phase-receipt': 'c3R1Yi1yZWNlaXB0',
    })
    res.end(stream)
    return
  }

  if (req.method === 'GET') {
    switch (path) {
      case '/api/lucid/status':
        return send(res, 200, status())
      case '/api/lucid/peers':
        return send(res, 200, peers())
      case '/api/lucid/models':
        return send(res, 200, models())
      case '/api/lucid/telemetry':
        return send(res, 200, { queue: { active_slots: 0, queued: 0, max_slots: 1 } })
      case '/api/lucid/probe':
        return send(res, 200, {
          hardware: hardware(),
          existing_inference: [],
          runtime: { status: 'ready' },
          discovered_models: [{ name: 'phi4-mini', path: 'C:\\models\\phi4.gguf' }],
          onboarding_completed: false,
          providing_enabled: true,
        })
      case '/api/lucid/runtime':
        return send(res, 200, {
          hardware: hardware(),
          runtime: {
            status: 'ready',
            pinned_path: 'C:\\lucid\\llama-server.exe',
            pinned_sha256: 'ab'.repeat(32),
            detected_path: null,
            downloadable_tag: 'b12651',
            downloadable_size_bytes: 38939211,
          },
        })
      case '/api/lucid/cluster':
        return send(res, 200, cluster())
      default:
        return send(res, 404, { error: 'not found' })
    }
  }

  switch (path) {
    case '/api/lucid/settings': {
      let restart = false
      if (typeof body.manual_pause === 'boolean') state.manualPause = body.manual_pause
      if (typeof body.auto_pause_on_battery === 'boolean')
        state.autoPauseOnBattery = body.auto_pause_on_battery
      if ('thermal_limit_c' in body) state.thermalLimitC = body.thermal_limit_c
      if (typeof body.serve_model_content === 'boolean')
        state.serveModelContent = body.serve_model_content
      if (typeof body.cluster_enabled === 'boolean') {
        state.clusterEnabled = body.cluster_enabled
        restart = true
      }
      if ('cluster_helper_budget_bytes' in body) {
        state.helperBudgetBytes = body.cluster_helper_budget_bytes
      }
      return send(res, 200, {
        onboarding_completed: false,
        serve_model_content: state.serveModelContent,
        cluster_enabled: state.clusterEnabled,
        cluster_rpc_peers: [],
        cluster_tensor_split: null,
        cluster_helper_budget_bytes: state.helperBudgetBytes,
        cluster_auto_split: true,
        cluster_slice_overrides: {},
        restart_required: restart,
        policy: {
          manual_pause: state.manualPause,
          auto_pause_on_battery: state.autoPauseOnBattery,
          thermal_limit_c: state.thermalLimitC,
        },
      })
    }
    case '/api/lucid/provide': {
      if (body.enable && body.confirm_permission !== true) {
        return send(res, 428, { error: 'confirm_permission is required' })
      }
      if (typeof body.model_name === 'string') {
        if (body.enable) state.provided.add(body.model_name)
        else state.provided.delete(body.model_name)
      }
      return send(res, 200, {
        providing_enabled: true,
        approved_provide_models: [...state.provided],
        imported_cid: null,
        runtime_ready: true,
        restart_required: false,
      })
    }
    case '/api/lucid/folders': {
      const folder = typeof body.path === 'string' ? body.path.trim() : ''
      if (folder.includes('nope')) {
        return send(res, 400, { error: 'That folder does not hold AI model files.' })
      }
      if (body.action === 'add' && !state.modelDirs.includes(folder)) state.modelDirs.push(folder)
      if (body.action === 'remove')
        state.modelDirs = state.modelDirs.filter((dir) => dir !== folder)
      return send(res, 200, { model_dirs: state.modelDirs, probe: { onboarding_completed: false } })
    }
    case '/api/lucid/invitations':
      return send(res, 201, {
        invitation: 'lucid://join/e2e-example-code',
        expires_at: new Date(Date.now() + 15 * 60_000).toISOString(),
        grant_expires_at: new Date(Date.now() + 7 * 24 * 3600_000).toISOString(),
      })
    case '/api/lucid/enroll':
      return send(res, 202, {
        state: 'pending',
        message: 'Asked to join. Waiting for the other computer.',
      })
    case '/api/lucid/probe/refresh':
      return send(res, 200, {
        hardware: hardware(),
        existing_inference: [],
        runtime: { status: 'ready' },
        discovered_models: [{ name: 'phi4-mini', path: 'C:\\models\\phi4.gguf' }],
        onboarding_completed: false,
        providing_enabled: true,
      })
    case '/api/lucid/runtime/setup':
      return send(res, 200, {
        detail:
          body.action === 'download_pinned'
            ? 'The pinned AI engine is installed.'
            : 'Using the engine already on this computer.',
        runtime: { status: 'ready' },
      })
    case '/api/lucid/cluster/rebalance':
      return send(res, 200, cluster())
    case '/api/lucid/cluster/plan':
      state.lastPlan = {
        plan_id: 'e2e-plan',
        model_alias: body.model_name ?? 'model',
        stages: (body.peers ?? []).map((peer, index) => ({
          stage_index: index,
          peer_id: peer.peer_id,
        })),
      }
      return send(res, 200, {
        verified: true,
        required_memory_bytes: 7381383680,
        signed_plan: state.lastPlan,
      })
    case '/api/lucid/cluster/execute':
      return send(res, 200, {
        verified: true,
        trust_label: 'trusted-circle-sharded',
        job_id: 'e2e-job',
        output_base64: Buffer.from('hi').toString('base64'),
        verification: {},
        receipts: [],
      })
    default:
      return send(res, 404, { error: 'not found' })
  }
})

server.listen(PORT, '127.0.0.1', () => {
  console.log(`stub LUCID on 127.0.0.1:${PORT}`)
})
