import assert from 'node:assert/strict'
import { test } from 'node:test'

import { Receipt } from '../dist-js/index.js'

const INIT = [0x1b, 0x40]
const bytes = (receipt) => Array.from(receipt.encode())
/** The printed lines of a receipt that has no styles. */
const lines = (receipt) => String.fromCharCode(...bytes(receipt).slice(2)).split('\n').slice(0, -1)

test('styles apply to one call only', () => {
  assert.deepEqual(bytes(new Receipt().text('A', { bold: true, align: 'center', size: 2 }).text('B')), [
    ...INIT,
    0x1b, 0x61, 1, 0x1b, 0x45, 1, 0x1d, 0x21, 0x11, 0x41, 0x0a, 0x1d, 0x21, 0, 0x1b, 0x45, 0, 0x1b, 0x61, 0,
    0x42, 0x0a,
  ])
})

test('wraps at spaces and inside long words', () => {
  const receipt = new Receipt({ columns: 10 })
  assert.deepEqual(lines(receipt.text('Kopi susu gula aren\n\n123456789012345 x')), [
    'Kopi susu', 'gula aren', '', '1234567890', '12345 x',
  ])
  assert.deepEqual(lines(new Receipt({ columns: 10 }).text('1234567890 abc')), ['1234567890', 'abc'])
})

test('rows fill the paper and wrap long cells', () => {
  const receipt = new Receipt({ columns: 20 })
    .row(['Kopi', '2', '30.000'])
    .row(['Nasi goreng spesial', '45.000'])
    .row([{ text: 'x', width: 5, align: 'right' }, { text: 'mid', align: 'center' }, { text: '1', width: 3 }])
  assert.deepEqual(lines(receipt), [
    'Kopi        2 30.000', 'Nasi goreng   45.000', 'spesial', '    x    mid       1',
  ])
  assert.throws(() => new Receipt({ columns: 10 }).row(['a', '1234567890']), /does not fit/)
})

test('wide text has fewer columns', () => {
  const text = String.fromCharCode(...bytes(new Receipt({ columns: 20 }).row(['A', 'B'], { size: 2 })))
  assert.ok(text.includes('A        B\n'))
})

test('selects the character table once, and only when needed', () => {
  assert.deepEqual(bytes(new Receipt({ code_page: 6 }).text('a').text('é€').text('漢ü')), [
    ...INIT, 0x61, 0x0a, 0x1b, 0x74, 6, 0xe9, 0x80, 0x0a, 0x3f, 0xfc, 0x0a,
  ])
})

test('text cannot smuggle in printer commands', () => {
  assert.deepEqual(bytes(new Receipt().text('\x1b@\x1dV')), [...INIT, 0x3f, 0x40, 0x3f, 0x56, 0x0a])
})

test('encodes QR codes and barcodes', () => {
  const qr = bytes(new Receipt().qrCode('é', { size: 4, error_correction: 'H' }))
  assert.deepEqual(qr.slice(5), [
    0x1d, 0x28, 0x6b, 4, 0, 0x31, 0x41, 0x32, 0,
    0x1d, 0x28, 0x6b, 3, 0, 0x31, 0x43, 4,
    0x1d, 0x28, 0x6b, 3, 0, 0x31, 0x45, 0x33,
    0x1d, 0x28, 0x6b, 5, 0, 0x31, 0x50, 0x30, 0xc3, 0xa9,
    0x1d, 0x28, 0x6b, 3, 0, 0x31, 0x51, 0x30,
    0x1b, 0x61, 0,
  ])
  const barcode = bytes(new Receipt().barcode('A{1'))
  assert.deepEqual(barcode.slice(-14), [2, 0x1d, 0x6b, 73, 6, 0x7b, 0x42, 0x41, 0x7b, 0x7b, 0x31, 0x1b, 0x61, 0])
  assert.throws(() => new Receipt().barcode('12', { format: 'EAN13' }), /not a valid EAN13/)
})

test('sends images in bands of one bit per dot', () => {
  const width = 96
  const height = 300
  const data = new Uint8ClampedArray(width * height * 4)
  // Transparent, except a black first column.
  for (let y = 0; y < height; y += 1) data[y * width * 4 + 3] = 255
  const image = bytes(new Receipt({ columns: 8 }).image({ width, height, data })).slice(5, -3)
  const first = image.slice(0, 8 + 12 * 255)
  const second = image.slice(first.length)
  assert.deepEqual(first.slice(0, 8), [0x1d, 0x76, 0x30, 0, 12, 0, 255, 0])
  assert.deepEqual(second.slice(0, 8), [0x1d, 0x76, 0x30, 0, 12, 0, 45, 0])
  assert.equal(second.length, 8 + 12 * 45)
  assert.deepEqual(second.slice(8, 32), [0x80, ...Array(11).fill(0), 0x80, ...Array(11).fill(0)])
})
