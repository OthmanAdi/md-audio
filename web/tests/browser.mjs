// In web/: npm install --no-save --package-lock=false playwright
// Run node tests/browser.mjs against a built site. MD_AUDIO_URL sets the URL;
// PLAYWRIGHT_PACKAGE can point to an external installation. BROWSER_CHANNEL
// selects a browser (Edge by default on Windows). Use npx playwright install
// chromium on systems without an installed channel. Test audio is muted.
import assert from 'node:assert/strict'
import { createRequire } from 'node:module'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { performance } from 'node:perf_hooks'

const require = createRequire(import.meta.url)
const { chromium } = require(process.env.PLAYWRIGHT_PACKAGE || 'playwright')
const url = process.env.MD_AUDIO_URL || 'http://127.0.0.1:4178/md-audio/'
const origin = new URL(url).origin
const folder = await mkdtemp(path.join(tmpdir(), 'md-audio-browser-'))
const browser = await chromium.launch({
  channel: process.env.BROWSER_CHANNEL || (process.platform === 'win32' ? 'msedge' : undefined),
  headless: true,
  args: ['--mute-audio'],
})

const sentence = 'A violet bicycle stood beside the station clock.'
const filename = 'Night train.md'
const errors = []
const remote = new Set()
const leaked = []
const timeout = 240_000

try {
  const context = await browser.newContext({ acceptDownloads: true, viewport: { width: 1280, height: 900 } })
  // Observe actual Web Audio buffers while leaving start(), stop() and output intact.
  await context.addInitScript(() => {
    window.__mdAudioBuffers = []
    const start = AudioBufferSourceNode.prototype.start
    AudioBufferSourceNode.prototype.start = function (...args) {
      const buffer = this.buffer
      if (buffer && buffer.length > 1000) {
        const pcm = buffer.getChannelData(0)
        const rms = Math.sqrt(pcm.reduce((sum, x) => sum + x * x, 0) / pcm.length)
        window.__mdAudioBuffers.push({ rms, rate: buffer.sampleRate })
      }
      return start.apply(this, args)
    }
  })
  context.on('request', req => {
    const u = new URL(req.url())
    if (!['http:', 'https:'].includes(u.protocol) || u.origin === origin) return
    remote.add(u.host)
    const payload = decodeURI(u.href) + ' ' + (req.postData() || '')
    if (payload.includes('violet') || payload.includes('Night train') || !['GET', 'HEAD', 'OPTIONS'].includes(req.method())) {
      leaked.push([req.method(), u.host, u.pathname])
    }
  })
  const page = await context.newPage()
  page.on('pageerror', e => { errors.push(e.message); console.error(e.message) })
  page.on('console', message => { if (message.type() === 'error') console.error(message.text()) })
  context.on('requestfailed', request => console.error('Request failed:', new URL(request.url()).pathname, request.failure()?.errorText))
  context.on('response', r => { if (r.status() >= 400) console.error('HTTP', r.status(), new URL(r.url()).pathname) })
  await page.goto(url)
  await page.getByRole('button', { name: 'Open Markdown', exact: true }).waitFor()
  await writeFile(path.join(folder, filename), '# Night train\n\n' + sentence + '\n\nShe folded the map.\n')
  const picker = page.waitForEvent('filechooser')
  await page.getByRole('button', { name: 'Open Markdown', exact: true }).click()
  await (await picker).setFiles(path.join(folder, filename))
  const play = page.getByRole('button', { name: 'Play document', exact: true })
  const stop = page.getByRole('button', { name: 'Stop playback', exact: true })
  const save = page.getByRole('link', { name: 'Save WAV', exact: true })
  await play.focus()
  const start = performance.now()
  await play.press('Enter')
  await page.waitForFunction(() => window.__mdAudioBuffers.some(b => b.rms > 0.003) || document.querySelector('[role="alert"]'), null, { timeout })
  assert.equal(await page.getByRole('alert').allTextContents().then(v => v.join(' ')), '')
  const firstBufferMs = Math.round(performance.now() - start)
  console.log('First real audio buffer scheduled after', firstBufferMs, 'ms')
  await stop.click()
  await page.getByRole('button', { name: /^(Play document|Read again)$/ }).click()
  await page.waitForFunction(() => window.__mdAudioBuffers.filter(b => b.rms > 0.003).length >= 2 || [...document.querySelectorAll('audio')].some(a => !a.paused), null, { timeout })
  const downloadPromise = page.waitForEvent('download', { timeout })
  await save.click({ timeout })
  const download = await downloadPromise
  const audioPath = path.join(folder, 'result.wav')
  await download.saveAs(audioPath)
  const wav = await readFile(audioPath)
  assert.equal(wav.toString('ascii', 0, 4), 'RIFF')
  assert.equal(wav.toString('ascii', 8, 12), 'WAVE')
  assert.equal(wav.toString('ascii', 36, 40), 'data')
  const rate = wav.readUInt32LE(24)
  const dataSize = wav.readUInt32LE(40)
  assert.equal(wav.readUInt16LE(22), 1)
  assert.equal(wav.readUInt16LE(34), 16)
  assert.equal(wav.length, dataSize + 44)
  assert.ok(rate >= 16000 && dataSize > rate * 2)
  let energy = 0
  for (let offset = 44; offset < wav.length; offset += 2) energy += (wav.readInt16LE(offset) / 32768) ** 2
  assert.ok(Math.sqrt(energy / (dataSize / 2)) > 0.003, 'WAV must contain actual non-silent audio')
  if (process.env.MD_AUDIO_KEEP_WAV) await writeFile(process.env.MD_AUDIO_KEEP_WAV, wav)
  assert.deepEqual(errors, [])
  assert.deepEqual(leaked, [])
  await page.setViewportSize({ width: 390, height: 844 })
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), 'Horizontal overflow on mobile')
  assert.ok(await save.isVisible())
  if (process.env.MD_AUDIO_SCREENSHOT) await page.screenshot({ path: process.env.MD_AUDIO_SCREENSHOT, fullPage: true })
  console.log(JSON.stringify({ firstBufferMs, seconds: dataSize / (2 * rate), rate, filename: download.suggestedFilename(), externalHosts: [...remote].sort() }))
} finally {
  await browser.close()
  await rm(folder, { recursive: true, force: true })
}
