#!/usr/bin/env node
// Write THIRD_PARTY_LICENSES.txt: the licence and copyright texts of the code
// compiled into what the installers ship. That is the service's Rust crates,
// the crates of the pinned LUCID source (deploy/third-party.lock), the Rust
// standard library and the dashboard's production npm packages. The build
// stops when a package has no text, no licence or a licence that is not in
// ALLOWED.
//
//   node scripts/third-party-licenses.mjs --system windows-x64 --out FILE
//
// Needs cargo, rustc, git and pnpm, and `pnpm install` done in dashboard/.
// The pinned LUCID source is fetched once into target/lucid-source;
// --lucid-source DIR uses a clean checkout of that commit instead. cargo
// downloads any crate it does not have yet. --root DIR is for the test.

import { execFileSync, execSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const TRIPLES = {
  'windows-x64': 'x86_64-pc-windows-msvc',
  'linux-x64': 'x86_64-unknown-linux-gnu',
  'macos-arm64': 'aarch64-apple-darwin',
}

// What a third-party package may be licensed under and still ship. A package
// under anything else stops the build until somebody has looked at it.
const ALLOWED = new Set([
  '0BSD', 'Apache-2.0', 'Apache-2.0 WITH LLVM-exception', 'BSD-2-Clause', 'BSD-3-Clause', 'BSL-1.0',
  'CC0-1.0', 'CDLA-Permissive-2.0', 'ISC', 'MIT', 'MIT-0', 'Unicode-3.0', 'Unlicense', 'Zlib',
])

// Packages under another licence that were decided on one by one: this name,
// this version, this licence. Their source goes into the release archive
// (scripts/third-party-sources.sh).
const DECIDED = new Set([
  'attohttpc 0.30.1: MPL-2.0',
  'option-ext 0.2.0: MPL-2.0',
])

// Whether an SPDX expression can be met with the licences above. AND needs both
// sides, OR needs one; "/" is the old way to write OR.
function allowed(expression) {
  const tokens = String(expression ?? '').replace(/\//g, ' OR ').match(/[()]|[^\s()]+/g) ?? []
  let at = 0
  const either = () => {
    let ok = all()
    while (tokens[at] === 'OR') { at++; ok = all() || ok }
    return ok
  }
  const all = () => {
    let ok = one()
    while (tokens[at] === 'AND') { at++; ok = one() && ok }
    return ok
  }
  const one = () => {
    if (tokens[at] === '(') {
      at++
      const ok = either()
      return tokens[at++] === ')' && ok
    }
    let id = tokens[at++]
    if (tokens[at] === 'WITH') { id += ` WITH ${tokens[at + 1]}`; at += 2 }
    return ALLOWED.has(id)
  }
  return tokens.length > 0 && either() && at === tokens.length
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
  // An empty file counts as missing.
  const files = licenseFiles(dir).filter((file) => read(path.join(dir, file)))
  if (!files.some((file) => TERMS_NAME.test(file.split(path.sep)[0]))) return []
  return files.map((file) => read(path.join(dir, file)))
}

const packages = []
const missing = []
const refused = []
function add(name, license, url, found) {
  const texts = found.filter(Boolean)
  if (texts.length === 0) missing.push(`${name} (${license ?? 'no licence'})`)
  else packages.push({ name, license, url: url ?? '', texts })
}
// add() for code that is not the project's own.
function addThirdParty(name, license, url, texts) {
  const entry = `${name}: ${license ?? 'no licence'}`
  if (!allowed(license) && !DECIDED.has(entry)) refused.push(entry)
  add(name, license, url, texts)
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
  // Workspace crates are the project's own. A crate kept beside them, such as a
  // patched copy, is not.
  for (const p of [...seen].filter((id) => !meta.workspace_members.includes(id)).map((id) => byId.get(id))) {
    const dir = path.dirname(p.manifest_path)
    const texts = licenseTexts(dir)
    // An override stands for one version and licence: a new one is looked at again.
    let override = overrides[`${p.name} ${p.version}`]
    if (override && override.license !== p.license) override = undefined
    if (texts.length === 0) {
      const own = []
      if (p.license_file) own.push(read(path.resolve(dir, p.license_file)))
      else if (override?.file) own.push(read(path.join(textsDir, override.file)))
      else if (override?.mit) own.push(mitFor(override.mit))
      // With its own text found, the vendored ones go with it.
      if (own.some(Boolean)) texts.push(...own, ...licenseFiles(dir).map((file) => read(path.join(dir, file))))
    }
    addThirdParty(`${p.name} ${p.version}`, p.license, p.repository, texts)
  }
}

function lockValue(key) {
  const lock = fs.readFileSync(path.join(root, 'deploy', 'third-party.lock'), 'utf8')
  const found = lock.match(new RegExp(`^\\s*${key}\\s*=\\s*"([^"]+)"`, 'm'))
  if (!found) throw new Error(`deploy/third-party.lock has no ${key}`)
  return found[1]
}

// Why dir is not a clean checkout of the commit; empty when it is one.
function notPinned(dir, commit) {
  if (!fs.existsSync(path.join(dir, '.git'))) return `${dir} is not a git checkout`
  const head = run('git', ['rev-parse', 'HEAD'], dir).trim()
  if (head !== commit) return `the LUCID source is at ${head}, not the pinned ${commit}`
  if (run('git', ['status', '--porcelain'], dir).trim()) return `the LUCID source in ${dir} has local changes`
  return ''
}

function lucidSource(commit) {
  if (args['lucid-source']) {
    const dir = path.resolve(args['lucid-source'])
    const why = notPinned(dir, commit)
    if (why) throw new Error(why)
    return dir
  }
  const kept = path.join(root, 'target', 'lucid-source', commit.slice(0, 12))
  if (fs.existsSync(kept) && !notPinned(kept, commit)) return kept
  const url = lockValue('lucid_source')
  fs.mkdirSync(path.dirname(kept), { recursive: true })
  const part = fs.mkdtempSync(`${kept}.part-`)
  try {
    // A stalled connection gives up after a minute, the whole fetch after ten.
    const git = (...argv) =>
      execFileSync('git', ['-c', 'http.lowSpeedLimit=1000', '-c', 'http.lowSpeedTime=60', ...argv],
        { cwd: part, stdio: ['ignore', 'pipe', 'inherit'], timeout: 600_000 })
    git('init', '-q')
    git('fetch', '-q', '--depth', '1', url, commit)
    git('checkout', '-q', 'FETCH_HEAD')
    fs.rmSync(kept, { recursive: true, force: true, maxRetries: 5 })
    fs.renameSync(part, kept)
  } catch (error) {
    throw new Error(`cannot fetch the pinned LUCID source ${commit} from ${url}: ${error.message}\n` +
      'Give a clean checkout of that commit with --lucid-source DIR.')
  } finally {
    fs.rmSync(part, { recursive: true, force: true, maxRetries: 5 })
  }
  const why = notPinned(kept, commit)
  if (why) throw new Error(why)
  return kept
}

function lucid() {
  const commit = lockValue('lucid_source_commit')
  if (!commit.startsWith(lockValue('lucid_commit'))) {
    throw new Error('lucid_source_commit and lucid_commit in deploy/third-party.lock disagree')
  }
  const dir = lucidSource(commit)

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
    addThirdParty('agency-agents data (in lucidd)', data.license, data.source_url, [text])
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
        addThirdParty(`${entry.name} ${entry.versions[i] ?? entry.versions[0]}`, license, entry.homepage, licenseTexts(dir))
      })
    }
  }
}

crates(path.join(root, 'service', 'Cargo.toml'), 'towncompute-service')
lucid()
rustStd()
npm()

if (refused.length) {
  console.error(`Licence not allowed: ${[...new Set(refused)].sort().join(', ')}`)
  console.error('Somebody has to decide whether it may ship (ALLOWED and DECIDED in scripts/third-party-licenses.mjs).')
}
if (missing.length) {
  console.error(`No licence text for: ${[...new Set(missing)].sort().join(', ')}`)
  console.error('Add the upstream text under deploy/license-texts and name the package, its version and its')
  console.error('licence in overrides.json.')
}
if (refused.length || missing.length) process.exit(1)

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
