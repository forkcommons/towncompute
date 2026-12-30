#!/usr/bin/env node
// Write THIRD_PARTY_LICENSES.txt: the licence and copyright texts of the code
// compiled into what the installers ship. That is the service's Rust crates,
// the crates of the pinned LUCID source (deploy/third-party.lock), the Rust
// standard library and the dashboard's production npm packages. The build
// stops when a package has no text.
//
//   node scripts/third-party-licenses.mjs --system windows-x64 --out FILE
//
// Needs cargo, rustc, git and pnpm, and `pnpm install` done in dashboard/.
// --lucid-source DIR uses a checkout of the pinned commit instead of fetching
// it. --root DIR is for the test.

import { execFileSync, execSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const TRIPLES = {
  'windows-x64': 'x86_64-pc-windows-msvc',
  'linux-x64': 'x86_64-unknown-linux-gnu',
  'macos-arm64': 'aarch64-apple-darwin',
}

const args = {}
for (let i = 2; i < process.argv.length; i += 2) args[process.argv[i].slice(2)] = process.argv[i + 1]
const triple = TRIPLES[args.system]
if (!triple || !args.out) {
  console.error('usage: third-party-licenses.mjs --system windows-x64|linux-x64|macos-arm64 --out FILE')
  process.exit(2)
}
const root = path.resolve(args.root ?? path.join(path.dirname(fileURLToPath(import.meta.url)), '..'))
const textsDir = path.join(root, 'deploy', 'license-texts')
const overrides = JSON.parse(fs.readFileSync(path.join(textsDir, 'overrides.json'), 'utf8')).crates

const run = (cmd, argv, cwd) =>
  execFileSync(cmd, argv, { cwd, encoding: 'utf8', maxBuffer: 1 << 29, stdio: ['ignore', 'pipe', 'inherit'] })

const read = (file) => fs.readFileSync(file, 'utf8').replace(/\r\n/g, '\n').trim()

const LICENSE_NAME = /^(licen[sc]e|copying|copyright|notice|unlicense)/i
// A file or folder that holds licence terms (a NOTICE or COPYRIGHT alone does not).
const TERMS_NAME = /^(licen[sc]e|copying|unlicense)/i
const SOURCE_FILE = /\.(rs|js|cjs|mjs|ts|py|c|h|json|toml)$/i
const SKIP_DIRS = new Set(['target', 'node_modules', 'test', 'tests', 'benches', 'examples', '.git'])

// The licence files in a package folder and below, as paths relative to it.
function licenseFiles(dir, depth = 0, inLicenseDir = false) {
  const found = []
  for (const entry of fs.readdirSync(dir, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1))) {
    if (entry.isDirectory()) {
      if (depth < 3 && !SKIP_DIRS.has(entry.name)) {
        const below = licenseFiles(path.join(dir, entry.name), depth + 1, LICENSE_NAME.test(entry.name))
        found.push(...below.map((file) => path.join(entry.name, file)))
      }
    } else if ((inLicenseDir || LICENSE_NAME.test(entry.name)) && !SOURCE_FILE.test(entry.name)) {
      found.push(entry.name)
    }
  }
  return found
}

// The texts of one package and of the code it vendors. Empty when the package
// has no licence of its own at its top level.
function licenseTexts(dir) {
  const files = licenseFiles(dir)
  if (!files.some((file) => TERMS_NAME.test(file.split(path.sep)[0]))) return []
  return files.map((file) => read(path.join(dir, file))).filter(Boolean)
}

const packages = []
const missing = []
function add(name, license, url, texts) {
  if (texts.length === 0) missing.push(name)
  else packages.push({ name, license, url: url ?? '', texts })
}

function mitFor(holder) {
  return `Copyright (c) ${holder}\n\n${read(path.join(textsDir, 'MIT.txt'))}`
}

// The crates linked into `rootName`: the normal (not dev or build) dependencies.
function crates(manifest, rootName) {
  const meta = JSON.parse(
    run('cargo', ['metadata', '--format-version', '1', '--locked', '--filter-platform', triple, '--manifest-path', manifest]),
  )
  const byId = new Map(meta.packages.map((p) => [p.id, p]))
  const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]))
  const queue = meta.workspace_members.filter((id) => byId.get(id).name === rootName)
  if (queue.length === 0) throw new Error(`${manifest} has no package ${rootName}`)
  const seen = new Set(queue)
  while (queue.length) {
    for (const dep of nodes.get(queue.pop()).deps) {
      if (!seen.has(dep.pkg) && dep.dep_kinds.some((k) => k.kind === null)) {
        seen.add(dep.pkg)
        queue.push(dep.pkg)
      }
    }
  }
  // Workspace crates have no registry source; their licence is the project's.
  for (const p of [...seen].map((id) => byId.get(id)).filter((p) => p.source !== null)) {
    const dir = path.dirname(p.manifest_path)
    const texts = licenseTexts(dir)
    const override = overrides[p.name]
    if (texts.length === 0) {
      const own = []
      if (p.license_file) own.push(read(path.resolve(dir, p.license_file)))
      else if (override?.file) own.push(read(path.join(textsDir, override.file)))
      else if (override?.mit) own.push(mitFor(override.mit))
      // With its own text found, the vendored ones go with it.
      if (own.length) texts.push(...own, ...licenseFiles(dir).map((file) => read(path.join(dir, file))))
    }
    add(`${p.name} ${p.version}`, p.license, p.repository, texts)
  }
}

function lockValue(key) {
  const lock = fs.readFileSync(path.join(root, 'deploy', 'third-party.lock'), 'utf8')
  const found = lock.match(new RegExp(`^\\s*${key}\\s*=\\s*"([^"]+)"`, 'm'))
  if (!found) throw new Error(`deploy/third-party.lock has no ${key}`)
  return found[1]
}

function lucid(work) {
  const commit = lockValue('lucid_source_commit')
  if (!commit.startsWith(lockValue('lucid_commit'))) {
    throw new Error('lucid_source_commit and lucid_commit in deploy/third-party.lock disagree')
  }
  let dir = args['lucid-source']
  if (!dir) {
    dir = path.join(work, 'lucid')
    fs.mkdirSync(dir)
    run('git', ['init', '-q'], dir)
    run('git', ['fetch', '-q', '--depth', '1', lockValue('lucid_source'), commit], dir)
    run('git', ['checkout', '-q', 'FETCH_HEAD'], dir)
  }
  const head = run('git', ['rev-parse', 'HEAD'], dir).trim()
  if (head !== commit) throw new Error(`the LUCID source is at ${head}, not the pinned ${commit}`)

  crates(path.join(dir, 'Cargo.toml'), 'lucidd')
  const own = fs.readdirSync(dir).filter((f) => LICENSE_NAME.test(f)).sort()
  add('LUCID library crates', 'AGPL-3.0-or-later and Apache-2.0', lockValue('lucid_source'),
    own.map((f) => read(path.join(dir, f))))

  // Data compiled into lucidd that has its own licence.
  const agents = path.join(dir, 'crates', 'lucidd', 'assets', 'agency_agents.json')
  if (fs.existsSync(agents)) {
    const text = read(path.join(textsDir, 'agency-agents.txt'))
    const data = JSON.parse(fs.readFileSync(agents, 'utf8'))
    if (!text.includes(data.source_commit)) {
      throw new Error(`deploy/license-texts/agency-agents.txt is not for commit ${data.source_commit}`)
    }
    add('agency-agents data (in lucidd)', data.license, data.source_url, [text])
  }
}

// The standard library's notices. The toolchain's own COPYRIGHT.html is about
// the compiler, which is not shipped.
function rustStd() {
  const dir = path.join(run('rustc', ['--print', 'sysroot']).trim(), 'share', 'doc', 'rust')
  const has = (file) => fs.existsSync(path.join(dir, file))
  const notice = ['COPYRIGHT-library.html', 'COPYRIGHT'].find(has)
  const terms = ['LICENSE-APACHE', 'LICENSE-MIT', 'licenses/Apache-2.0.txt', 'licenses/MIT.txt'].filter(has)
  const texts = notice && terms.length ? [notice, ...terms].map((f) => read(path.join(dir, f))) : []
  if (notice?.endsWith('.html')) texts[0] = texts[0] && htmlText(texts[0])
  add('Rust standard library', 'MIT OR Apache-2.0', 'https://github.com/rust-lang/rust', texts.filter(Boolean))
}

function htmlText(html) {
  const entities = { lt: '<', gt: '>', quot: '"', apos: "'", amp: '&' }
  return html
    .replace(/<[^>]*>/g, '')
    .replace(/&(#\d+|#x[0-9a-f]+|lt|gt|quot|apos|amp);/gi, (all, name) => {
      if (name[0] !== '#') return entities[name.toLowerCase()]
      return String.fromCodePoint(name[1] === 'x' ? parseInt(name.slice(2), 16) : Number(name.slice(1)))
    })
    .replace(/\n\s*\n+/g, '\n\n')
    .trim()
}

function npm() {
  // A shell, because pnpm is a .cmd file on Windows.
  const listed = JSON.parse(
    execSync('pnpm licenses list --prod --json', { cwd: path.join(root, 'dashboard'), encoding: 'utf8', maxBuffer: 1 << 29 }),
  )
  for (const [license, entries] of Object.entries(listed)) {
    for (const entry of entries) {
      entry.paths.forEach((dir, i) => {
        add(`${entry.name} ${entry.versions[i] ?? entry.versions[0]}`, license, entry.homepage, licenseTexts(dir))
      })
    }
  }
}

const work = fs.mkdtempSync(path.join(os.tmpdir(), 'tc-licenses-'))
try {
  crates(path.join(root, 'service', 'Cargo.toml'), 'towncompute-service')
  lucid(work)
  rustStd()
  npm()
} finally {
  fs.rmSync(work, { recursive: true, force: true, maxRetries: 5 })
}

if (missing.length) {
  console.error(`No licence text for: ${[...new Set(missing)].sort().join(', ')}`)
  console.error('Add the upstream text under deploy/license-texts and name it in overrides.json.')
  process.exit(1)
}

// One entry per package, then each different text once.
const unique = new Map()
const listing = new Map()
for (const p of packages) {
  listing.set(p.name, [p.license, p.url].filter(Boolean).join('  '))
  for (const text of p.texts) {
    if (!unique.has(text)) unique.set(text, new Set())
    unique.get(text).add(p.name)
  }
}
const rule = '='.repeat(72)
const out = [
  'Third-party code compiled into TownCompute, LUCID and the dashboard,',
  `for ${args.system}. TownCompute's own licence is in LICENSE.`,
  '',
  ...[...listing.keys()].sort().map((name) => `${name}  ${listing.get(name)}`),
]
for (const [text, names] of unique) {
  out.push('', rule, `Applies to: ${[...names].sort().join(', ')}`, rule, '', text)
}
fs.writeFileSync(args.out, `${out.join('\n')}\n`)
console.log(`${args.out}: ${listing.size} packages, ${unique.size} texts`)
