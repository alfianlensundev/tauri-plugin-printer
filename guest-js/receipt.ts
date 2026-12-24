import type {
  BarcodeOptions,
  QrCodeOptions,
  ReceiptAlign,
  ReceiptCell,
  ReceiptImage,
  ReceiptImageOptions,
  ReceiptOptions,
  ReceiptTextStyle,
} from './types'

const ESC = 0x1b
const GS = 0x1d
const LINE_FEED = 0x0a

/** Width of a character in the standard font, in dots. */
const CHARACTER_DOTS = 12
/** Taller images are sent in bands, because small printers have little memory. */
const BAND_ROWS = 255

const ALIGN: Record<ReceiptAlign, number> = { left: 0, center: 1, right: 2 }

const BARCODES = {
  'UPC-A': { code: 65, pattern: /^\d{11,12}$/ },
  EAN13: { code: 67, pattern: /^\d{12,13}$/ },
  EAN8: { code: 68, pattern: /^\d{7,8}$/ },
  CODE39: { code: 69, pattern: /^[0-9A-Z $%+\-./]+$/ },
  ITF: { code: 70, pattern: /^(?:\d\d)+$/ },
  CODE128: { code: 73, pattern: /^[\x20-\x7e]+$/ },
} as const

/** Characters of Windows-1252 from 0x80 on that differ from Latin-1. */
const WINDOWS_1252 = '€\u0081‚ƒ„…†‡ˆ‰Š‹Œ\u008dŽ\u008f\u0090‘’“”•–—˜™š›œ\u009džŸ'

/** Exactly one entry per column, so that lengths can be used for alignment. */
const encodeText = (text: string): number[] =>
  Array.from(text.normalize('NFC'), (character) => {
    const code = character.codePointAt(0)!
    if ((code >= 0x20 && code < 0x7f) || (code >= 0xa0 && code <= 0xff)) return code
    const index = WINDOWS_1252.indexOf(character)
    return index >= 0 && code > 0xff ? 0x80 + index : 0x3f
  })

const integer = (value: number, min: number, max: number, label: string): number => {
  if (!Number.isInteger(value) || value < min || value > max) {
    throw new Error(`${label} must be a whole number from ${min} to ${max}`)
  }
  return value
}

/** Splits text into lines at spaces, and inside words that are too long. */
const wrap = (text: string, width: number): string[] =>
  text.split(/\r\n|\r|\n/).flatMap((paragraph) => {
    const lines: string[] = []
    let line = ''
    // Each part is a word with the spaces after it.
    for (const part of paragraph.replace(/\t/g, ' ').normalize('NFC').match(/^ +|[^ ]+ */g) ?? []) {
      let word = Array.from(part)
      if (Array.from(line).length + Array.from(part.trimEnd()).length > width && line.trim()) {
        lines.push(line.trimEnd())
        line = ''
      }
      while (word.length > width && part.trimEnd().length > width) {
        lines.push(word.slice(0, width).join(''))
        word = word.slice(width)
      }
      line += word.join('')
    }
    lines.push(line.trimEnd())
    return lines
  })

const pad = (text: string, width: number, align: ReceiptAlign): string => {
  const space = Math.max(width - Array.from(text).length, 0)
  const before = align === 'left' ? 0 : align === 'right' ? space : Math.floor(space / 2)
  return ' '.repeat(before) + text + ' '.repeat(space - before)
}

/** Draws the image on white, scaled to `width` dots. */
const toPixels = (image: ReceiptImage, width: number): ImageData => {
  if ('data' in image && image.width === width) return image

  const sourceWidth = 'naturalWidth' in image ? image.naturalWidth : image.width
  const sourceHeight = 'naturalHeight' in image ? image.naturalHeight : image.height
  if (!sourceWidth || !sourceHeight) throw new Error('The image is empty or has not loaded yet')

  let source: CanvasImageSource
  if ('data' in image) {
    const copy = document.createElement('canvas')
    copy.width = image.width
    copy.height = image.height
    copy.getContext('2d')!.putImageData(image, 0, 0)
    source = copy
  } else {
    source = image
  }

  const canvas = document.createElement('canvas')
  canvas.width = width
  canvas.height = Math.max(Math.round((sourceHeight * width) / sourceWidth), 1)
  const context = canvas.getContext('2d')
  if (!context) throw new Error('Failed to read the image')
  context.fillStyle = '#fff'
  context.fillRect(0, 0, canvas.width, canvas.height)
  context.drawImage(source, 0, 0, canvas.width, canvas.height)
  return context.getImageData(0, 0, canvas.width, canvas.height)
}

/** One bit per dot, rows padded to whole bytes, 1 is black. */
const toBits = ({ data, width, height }: ImageData, dither: boolean): Uint8Array => {
  const gray = new Float32Array(width * height)
  for (let index = 0; index < gray.length; index += 1) {
    const pixel = index * 4
    const light = 0.299 * data[pixel] + 0.587 * data[pixel + 1] + 0.114 * data[pixel + 2]
    gray[index] = 255 - ((255 - light) * data[pixel + 3]) / 255
  }

  const stride = Math.ceil(width / 8)
  const bits = new Uint8Array(stride * height)
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const index = y * width + x
      const black = gray[index] < 128
      if (black) bits[y * stride + (x >> 3)] |= 0x80 >> (x & 7)
      if (!dither) continue
      // Floyd-Steinberg: pass the rounding error on to the dots not done yet.
      const error = (gray[index] - (black ? 0 : 255)) / 16
      if (x + 1 < width) gray[index + 1] += error * 7
      if (y + 1 < height) {
        if (x > 0) gray[index + width - 1] += error * 3
        gray[index + width] += error * 5
        if (x + 1 < width) gray[index + width + 1] += error
      }
    }
  }
  return bits
}

/**
 * Builds a receipt as ESC/POS commands, which most receipt printers understand.
 *
 * Styles apply to one call only, so nothing carries over to the next line.
 */
export class Receipt {
  /** Characters per line in the standard font. */
  readonly columns: number
  private readonly codePage: number
  private readonly chunks: Uint8Array[] = []
  private codePageSelected = false

  constructor(options: ReceiptOptions = {}) {
    this.columns = integer(options.columns ?? 48, 8, 255, 'columns')
    this.codePage = integer(options.code_page ?? 16, 0, 255, 'code_page')
    // Clears styles left behind by an earlier, interrupted receipt.
    this.push(ESC, 0x40)
  }

  /** Printable width in dots, which is also the width of full-size images. */
  get dots(): number {
    return this.columns * CHARACTER_DOTS
  }

  /** Prints text, wrapped at spaces, and ends the line. */
  text(value: string, style: ReceiptTextStyle = {}): this {
    return this.styled(style, (columns) => wrap(value, columns))
  }

  /**
   * Prints cells next to each other. A cell without `width` is as wide as its
   * text, except the first of those, which takes the space that is left.
   */
  row(cells: Array<string | ReceiptCell>, style: Omit<ReceiptTextStyle, 'align'> = {}): this {
    if (!cells.length) throw new Error('A row needs at least one cell')
    return this.styled(style, (columns) => {
      const items = cells.map((cell) => (typeof cell === 'string' ? { text: cell } : cell) as ReceiptCell)
      const flexible = items.findIndex((item) => item.width === undefined)
      const widths = items.map((item, index) => {
        if (item.width !== undefined) return integer(item.width, 1, columns, 'cell width')
        return index === flexible ? 0 : Array.from(item.text.normalize('NFC')).length
      })
      const available = columns - (items.length - 1)
      const used = widths.reduce((sum, width) => sum + width, 0)
      if (used + (flexible >= 0 ? 1 : 0) > available) throw new Error('The row does not fit on the paper')
      if (flexible >= 0) widths[flexible] = available - used

      const wrapped = items.map((item, index) => (widths[index] ? wrap(item.text, widths[index]) : ['']))
      const height = Math.max(...wrapped.map((lines) => lines.length))
      return Array.from({ length: height }, (_, line) =>
        items
          .map((item, index) => {
            const align = item.align ?? (index > 0 && index === items.length - 1 ? 'right' : 'left')
            return pad(wrapped[index][line] ?? '', widths[index], align)
          })
          .join(' ')
          .trimEnd(),
      )
    })
  }

  /** Prints a line across the paper. */
  divider(character = '-'): this {
    if (Array.from(character).length !== 1) throw new Error('divider requires one character')
    return this.text(character.repeat(this.columns))
  }

  feed(lines = 1): this {
    return this.push(ESC, 0x64, integer(lines, 0, 255, 'lines'))
  }

  /** Prints an image that has already loaded, in black and white. */
  image(image: ReceiptImage, options: ReceiptImageOptions = {}): this {
    const width = integer(options.width ?? this.dots, 1, this.dots, 'image width')
    const pixels = toPixels(image, width)
    const bits = toBits(pixels, options.dither ?? true)
    const stride = Math.ceil(width / 8)
    this.align(options.align)
    for (let row = 0; row < pixels.height; row += BAND_ROWS) {
      const rows = Math.min(BAND_ROWS, pixels.height - row)
      this.push(GS, 0x76, 0x30, 0, stride & 0xff, stride >> 8, rows, 0)
      this.chunks.push(bits.slice(row * stride, (row + rows) * stride))
    }
    return this.align()
  }

  qrCode(value: string, options: QrCodeOptions = {}): this {
    const data = new TextEncoder().encode(value)
    if (!data.length || data.length > 2953) throw new Error('A QR code holds 1 to 2953 bytes')
    const size = integer(options.size ?? 6, 1, 16, 'QR code size')
    const level = 'LMQH'.indexOf(options.error_correction ?? 'M')
    if (level < 0) throw new Error('error_correction must be L, M, Q, or H')
    const length = data.length + 3
    this.align(options.align)
    this.push(GS, 0x28, 0x6b, 4, 0, 0x31, 0x41, 0x32, 0)
    this.push(GS, 0x28, 0x6b, 3, 0, 0x31, 0x43, size)
    this.push(GS, 0x28, 0x6b, 3, 0, 0x31, 0x45, 0x30 + level)
    this.push(GS, 0x28, 0x6b, length & 0xff, length >> 8, 0x31, 0x50, 0x30, ...data)
    this.push(GS, 0x28, 0x6b, 3, 0, 0x31, 0x51, 0x30)
    return this.align()
  }

  barcode(value: string, options: BarcodeOptions = {}): this {
    const format = options.format ?? 'CODE128'
    const barcode = BARCODES[format]
    if (!barcode) throw new Error(`Unknown barcode format: ${format}`)
    if (!barcode.pattern.test(value)) throw new Error(`"${value}" is not a valid ${format} barcode`)
    // CODE128 needs its character set, and uses `{` as the escape character.
    const data = encodeText(format === 'CODE128' ? `{B${value.replace(/\{/g, '{{')}` : value)
    if (data.length > 255) throw new Error('The barcode is too long')
    this.align(options.align)
    this.push(GS, 0x68, integer(options.height ?? 80, 1, 255, 'barcode height'))
    this.push(GS, 0x77, integer(options.width ?? 2, 2, 6, 'barcode width'))
    this.push(GS, 0x48, options.show_text ?? true ? 2 : 0)
    this.push(GS, 0x6b, barcode.code, data.length, ...data)
    return this.align()
  }

  /** Feeds the paper to the cutter and cuts it. */
  cut(options: { full?: boolean } = {}): this {
    return this.push(GS, 0x56, options.full ? 65 : 66, 0)
  }

  /** Opens the cash drawer connected to the printer. */
  openDrawer(pin: 2 | 5 = 2): this {
    if (pin !== 2 && pin !== 5) throw new Error('pin must be 2 or 5')
    return this.push(ESC, 0x70, pin === 2 ? 0 : 1, 25, 250)
  }

  /** Adds printer commands that have no method of their own. */
  raw(bytes: Uint8Array | number[]): this {
    this.chunks.push(Uint8Array.from(bytes))
    return this
  }

  encode(): Uint8Array {
    const result = new Uint8Array(this.chunks.reduce((length, chunk) => length + chunk.length, 0))
    let offset = 0
    for (const chunk of this.chunks) {
      result.set(chunk, offset)
      offset += chunk.length
    }
    return result
  }

  private push(...bytes: number[]): this {
    this.chunks.push(Uint8Array.from(bytes))
    return this
  }

  private align(align: ReceiptAlign = 'left'): this {
    if (!(align in ALIGN)) throw new Error('align must be left, center, or right')
    return this.push(ESC, 0x61, ALIGN[align])
  }

  private styled(style: ReceiptTextStyle, layout: (columns: number) => string[]): this {
    const { size = 1 } = style
    const width = integer(typeof size === 'number' ? size : size.width ?? 1, 1, 8, 'text size')
    const height = integer(typeof size === 'number' ? size : size.height ?? 1, 1, 8, 'text size')
    const lines = layout(Math.floor(this.columns / width)).map(encodeText)

    if (!this.codePageSelected && lines.some((line) => line.some((code) => code >= 0x80))) {
      this.push(ESC, 0x74, this.codePage)
      this.codePageSelected = true
    }
    if (style.align) this.align(style.align)
    if (style.bold) this.push(ESC, 0x45, 1)
    if (style.underline) this.push(ESC, 0x2d, 1)
    if (style.invert) this.push(GS, 0x42, 1)
    if (width > 1 || height > 1) this.push(GS, 0x21, ((width - 1) << 4) | (height - 1))
    for (const line of lines) this.push(...line, LINE_FEED)
    if (width > 1 || height > 1) this.push(GS, 0x21, 0)
    if (style.invert) this.push(GS, 0x42, 0)
    if (style.underline) this.push(ESC, 0x2d, 0)
    if (style.bold) this.push(ESC, 0x45, 0)
    if (style.align) this.align()
    return this
  }
}
